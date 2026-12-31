//! State the views read: a [`Stores`] bag of entities holding view-models. Views observe them and re-render on
//! `cx.notify()`. What the person does goes out as an [`Intent`] to the [`Backend`]: the wiring step implements
//! it over `hz_core::Core` (and feeds the stores from `WatchDrafts`, `GetDay`, the session); [`crate::mock`]
//! fills the stores with the design's mock numbers and answers with a [`MockBackend`].
//!
//! The undo windows of DESIGN.md §9.12 live here: a confirm or a reject is held locally while its undo toast is
//! open (6 s for one, 8 s for all, each from its own tap on) and sent when the toast ends ([`Toasts::on_end`]), when the app goes to the background or on navigation away
//! ([`InboxStore::flush`], which also takes the toast away); «Отменить» simply puts the card back.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, Context, Entity, SharedString, Task, WeakEntity};
use jiff::civil::Date;

use crate::{
    design::{TOAST_INFO, UNDO_ALL, UNDO_ONE},
    fmt::{self, Clock},
    icons::Ic,
    model::{
        day::Today,
        draft::{ConfirmAll, Draft, Status, confirm_all},
        edit::{self, DraftEdit},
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
    /// «Записать все»: (id, version, answer).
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
    /// An instant edit (ADR-0004): a chip or an answer with its patch, an edit by hand, «Отменить». `op` names it
    /// for [`InboxStore::edit_done`] / [`InboxStore::edit_failed`]; `version` is the one the person saw.
    EditDraft {
        id: i64,
        version: i32,
        op: u64,
        edit: crate::model::edit::DraftEdit,
    },
    /// «Отдельно» / «Отделить фото»: the photos of a join leave the draft for a draft of their own.
    DetachPhotos {
        id: i64,
        join_id: String,
    },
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
    /// Sent when the undo window of «Удалить приём» ends; `day` is the meal's day as the app knew it (the
    /// history asks that day again once the deletion is done).
    DeleteMeal {
        id: i64,
        day: Option<Date>,
    },
    /// S42 «Добавить продукт»: `SearchFoods(query)` (empty: the frequent ones), answered with
    /// `MealsStore::set_foods(seq, …)`.
    SearchFoods {
        query: String,
        seq: u64,
    },
    /// S42 → S22 «новый» over S21: the item joins the saved meal (`UpdateMeal(items)`, like the grams).
    AddMealItem {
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
    /// The person's water containers (ADR-0005): pours, the list's writes, the editor's photo.
    Water(crate::screens::water::containers::WaterIntent),
    /// S26 «…» → «Записать вес»: `AddWeight(kg, update_profile)`.
    AddWeight {
        kg: f64,
        update_profile: bool,
    },
    // ------------------------------------------------ «Что приготовить»: S41 (`screens::recipe`)
    /// S41 opened: `GetRecipeContext` (what is left of today's norm, the week's purchases), answered with
    /// `RecipeStore::set_context`.
    LoadRecipeContext,
    /// «Что приготовить»: `SuggestRecipe`. A follow-up repeats the opening ask (`pantry`, `use_purchases`) and
    /// carries the previous answer: the service keeps no thread. Answered with `RecipeStore::answered`.
    SuggestRecipe {
        pantry: String,
        use_purchases: bool,
        follow_up: String,
        previous: String,
    },
    // ------------------------------------------------ «Сообщить о проблеме», the reports, the tour (ADR-0006)
    Feedback(crate::screens::feedback::store::FeedbackIntent),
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
            Intent::EditDraft { .. } => "EditDraft",
            Intent::DetachPhotos { .. } => "DetachPhotos",
            Intent::SearchFoods { .. } => "SearchFoods",
            Intent::AddMealItem { .. } => "AddMealItem",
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
                A::SetGalleryCleanup { .. } => "Account::SetGalleryCleanup",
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
                A::SaveLanguage { .. } => "Account::SaveLanguage",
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
            Intent::Water(w) => w.name(),
            Intent::AddWeight { .. } => "AddWeight",
            Intent::LoadRecipeContext => "LoadRecipeContext",
            Intent::SuggestRecipe { .. } => "SuggestRecipe",
            Intent::Feedback(f) => f.name(),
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
    /// The composer of S41: `Transcribe`, then `SuggestRecipe` (what is at home, or a follow-up).
    Recipe,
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
    /// When it was first shown: an undo toast that comes back from under a newer one has this much less time left.
    pub since: Instant,
}

/// What runs once a toast has left the screen.
type OnEnd = Box<dyn FnOnce(&mut App)>;

/// One toast on screen at a time (§9.18). Every undo toast has its own window from the moment it is shown: a newer one
/// lies over it and neither stops nor delays it (a deck swiped fast sends each decision after its own 6 s). An error
/// comes on top at once; an info toast waits until no undo window is open.
pub struct Toasts {
    /// The open undo windows, the newest last.
    undos: Vec<Toast>,
    /// The toast over them: an error, or anything while no undo window is open.
    over: Option<Toast>,
    /// Infos waiting for the undo windows, and errors a newer undo toast covered.
    queue: Vec<Toast>,
    next: u64,
    timers: HashMap<u64, Task<()>>,
    ends: HashMap<u64, OnEnd>,
}

impl Toasts {
    pub fn new() -> Self {
        Self {
            undos: vec![],
            over: None,
            queue: vec![],
            next: 1,
            timers: HashMap::new(),
            ends: HashMap::new(),
        }
    }

    /// Runs `f` once toast `id` has left the screen for whatever reason: its time ran out, it was dismissed (its
    /// action, a flush), it was replaced, or it was taken off the queue before it showed. An undo window commits
    /// its held action here (§9.12 «sent when the toast ends»): its time runs from the decision, also while a newer
    /// toast lies over it. `f` runs after the current update: the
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
        self.over.as_ref().or(self.undos.last())
    }

    /// Toast `id` while it is on screen, lies under a newer one or waits for its turn.
    pub fn get(&self, id: u64) -> Option<&Toast> {
        self.over
            .iter()
            .chain(&self.undos)
            .chain(&self.queue)
            .find(|t| t.id == id)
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
            since: Instant::now(),
        };
        if undo {
            // Over whatever is there; an error it covers comes back after the undo windows.
            if let Some(old) = self.over.take() {
                self.timers.remove(&old.id);
                if old.duration.is_none() {
                    self.queue.insert(0, old);
                } else {
                    self.ended(old.id, cx);
                }
            }
            self.start_timer(&t, cx);
            self.undos.push(t);
        } else if self.undos.is_empty() || duration.is_none() {
            self.start(t, cx);
        } else {
            self.queue.push(t);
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

    /// Shows a toast that is no undo window, in place of the one before it.
    fn start(&mut self, mut t: Toast, cx: &mut Context<Self>) {
        let id = t.id;
        t.since = Instant::now();
        self.start_timer(&t, cx);
        if let Some(old) = self.over.replace(t)
            && old.id != id
        {
            self.timers.remove(&old.id);
            self.ended(old.id, cx);
        }
    }

    fn start_timer(&mut self, t: &Toast, cx: &mut Context<Self>) {
        let (id, Some(d)) = (t.id, t.duration) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(d).await;
            let _ = this.update(cx, |t, cx| {
                // This runs inside the toast's own timer: let it finish instead of cancelling it.
                if let Some(task) = t.timers.remove(&id) {
                    task.detach();
                }
                t.dismiss(id, cx)
            });
        });
        self.timers.insert(id, task);
    }

    /// Another text for toast `id` (a part of what it tells of was taken back).
    pub fn retell(&mut self, id: u64, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let all = self.over.iter_mut().chain(&mut self.undos);
        if let Some(t) = all.chain(&mut self.queue).find(|t| t.id == id) {
            t.text = text.into();
            cx.notify();
        }
    }

    /// Hides toast `id` (its window ended or the person acted) and shows the next one.
    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.over.as_ref().is_some_and(|c| c.id == id) {
            self.over = None;
        } else if let Some(i) = self.undos.iter().position(|t| t.id == id) {
            self.undos.remove(i);
        } else if let Some(i) = self.queue.iter().position(|t| t.id == id) {
            self.queue.remove(i);
        } else {
            return;
        }
        self.timers.remove(&id);
        self.ended(id, cx);
        if self.over.is_none() && self.undos.is_empty() && !self.queue.is_empty() {
            let next = self.queue.remove(0);
            self.start(next, cx);
        }
        cx.notify();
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

/// An instant edit on its way (ADR-0004): the cards show it over the server's copy until it is answered.
#[derive(Clone, Debug)]
struct PendingEdit {
    op: u64,
    id: i64,
    edit: DraftEdit,
    /// The version it was sent with: a server copy newer than that already has it (or was changed by something
    /// else, and the answer will say so). None: waiting behind another edit of the draft.
    sent_at: Option<i32>,
}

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
    /// STALE drafts the person has looked at: they go with «Записать все» again («yes, after a look»).
    stale_seen: HashSet<i64>,
    refresh_timeout: Option<Task<()>>,
    /// Instant edits not answered yet, oldest first.
    pending: Vec<PendingEdit>,
    next_op: u64,
    /// What «Отменить» of the last instant edit of a draft brings back (the card as it was before it).
    undo_to: HashMap<i64, Draft>,
    /// The undo toast of the last instant edit of a draft: a confirm or a reject of the draft takes it away.
    edit_toasts: HashMap<i64, u64>,
    /// The toast «Вернул как было» of the last undone edit.
    undone_toast: Option<u64>,
    /// What was saved since the person came to «Нашлось», by draft: «Записано 1 278 ккал» of the empty deck.
    logged: HashMap<i64, i64>,
    /// The draft whose card «Нашлось» puts on top when it draws the next time.
    focus: Cell<Option<i64>>,
    /// Drafts confirmed on «Сегодня»: gone from here as if they were confirmed here ([`InboxStore::follow_day`]).
    taken: Vec<i64>,
    day: Entity<TodayStore>,
    /// The server applies chips and edits by hand at once (ADR-0004). Off once it answered UNIMPLEMENTED (an
    /// older server): every chip then asks the AI, and edits by hand go to it in words.
    pub instant: bool,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl InboxStore {
    pub fn new(
        today: Date,
        backend: Rc<dyn Backend>,
        toasts: Entity<Toasts>,
        day: Entity<TodayStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&day, |s, day, cx| s.follow_day(&day, cx))
            .detach();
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
            pending: vec![],
            next_op: 1,
            undo_to: HashMap::new(),
            edit_toasts: HashMap::new(),
            undone_toast: None,
            logged: HashMap::new(),
            focus: Cell::new(None),
            taken: vec![],
            day,
            instant: true,
            backend,
            toasts,
        }
    }

    /// The drafts confirmed on «Сегодня» leave the deck and the badge with the tap there, and are back with its
    /// «Отменить»; once sent they are gone, as after an undo window of this store.
    fn follow_day(&mut self, day: &Entity<TodayStore>, cx: &mut Context<Self>) {
        let (taken, sent) = {
            let d = day.read(cx);
            (d.taken(), d.sent())
        };
        let gone = self.drop_sent(&sent);
        if gone || self.taken != taken {
            self.taken = taken;
            cx.notify();
        }
    }

    /// Takes the sent drafts off the list; they stop counting at once (the server's next `open_count` agrees).
    fn drop_sent(&mut self, ids: &[i64]) -> bool {
        let n = self.drafts.len();
        let open = self
            .drafts
            .iter()
            .filter(|d| d.open() && ids.contains(&d.id))
            .count() as u32;
        self.open_count = self.open_count.saturating_sub(open);
        self.drafts.retain(|d| !ids.contains(&d.id));
        self.drafts.len() != n
    }

    /// The drafts on screen: everything not held in an undo window, with the instant edits on their way.
    pub fn visible(&self) -> Vec<Draft> {
        self.drafts
            .iter()
            .filter(|d| !self.is_held(d.id))
            .map(|d| self.shown(d))
            .collect()
    }

    /// Draft `id` as on screen (None: not there, or held in an undo window).
    pub fn shown_draft(&self, id: i64) -> Option<Draft> {
        self.drafts
            .iter()
            .find(|d| d.id == id && !self.is_held(id))
            .map(|d| self.shown(d))
    }

    /// The server's copy with the edits not answered yet (an edit the copy already has is not applied twice).
    fn shown(&self, base: &Draft) -> Draft {
        let mut d = base.clone();
        for p in self.pending.iter().filter(|p| p.id == base.id) {
            if p.sent_at.is_some_and(|v| base.version > v) {
                continue;
            }
            if let Ok(next) = edit::apply(&d, &p.edit, self.undo_to.get(&base.id)) {
                d = next;
            }
        }
        d
    }

    /// Draft `id` has instant edits on their way.
    pub fn editing(&self, id: i64) -> bool {
        self.pending.iter().any(|p| p.id == id)
    }

    /// An instant edit of draft `id` (ADR-0004): shown at once, sent, and answered with
    /// [`InboxStore::edit_done`] or [`InboxStore::edit_failed`]. `what` names it in the undo toast («со сметаной»,
    /// «сметана 50 г»). False: the edit does not fit the proposal (its reason is a toast) and nothing changed.
    pub fn edit(&mut self, id: i64, e: DraftEdit, what: &str, cx: &mut Context<Self>) -> bool {
        let Some(base) = self.drafts.iter().find(|d| d.id == id).cloned() else {
            return false;
        };
        let now = self.shown(&base);
        let next = match edit::apply(&now, &e, self.undo_to.get(&id)) {
            Ok(n) => n,
            Err(err) => {
                let msg = if err == hz_core::patch::PatchError::LastItem {
                    t!(
                        "Последнюю позицию не убрать — если ничего не ели, удали черновик.",
                        "The last item can't go — if nothing was eaten, delete the draft."
                    )
                } else {
                    t!(
                        "Так не получится: проверь граммы и числа.",
                        "That won't work: check the grams and numbers."
                    )
                };
                self.toasts.update(cx, |t, cx| {
                    t.show(Ic::TriangleAlert, msg, None, Some(TOAST_INFO), false, cx);
                });
                return false;
            }
        };
        let undo = matches!(e, DraftEdit::Undo);
        if !undo {
            self.undo_to.insert(id, now);
        }
        let op = self.next_op;
        self.next_op += 1;
        self.pending.push(PendingEdit {
            op,
            id,
            edit: e.clone(),
            sent_at: None,
        });
        cx.notify();
        let kcal = next
            .proposal
            .as_ref()
            .map(|p| fmt::kcal(p.kcal as f64))
            .unwrap_or_default();
        if undo {
            // Its «Отменить» is used up.
            if let Some(t) = self.edit_toasts.remove(&id) {
                self.toasts.update(cx, |ts, cx| ts.dismiss(t, cx));
            }
            let text = tf!("Вернул как было · {kcal}", "Back as it was · {kcal}");
            self.undone_toast = Some(self.toasts.update(cx, |t, cx| {
                t.show(Ic::RotateCcw, text, None, Some(TOAST_INFO), false, cx)
            }));
        } else {
            let text = tf!("Учёл: {what} · {kcal}", "Applied: {what} · {kcal}");
            let this = cx.entity().downgrade();
            let act = ToastAction {
                label: t!("Отменить", "Undo").into(),
                run: Rc::new(move |_, cx| {
                    let _ = this.update(cx, |s, cx| {
                        s.edit(id, DraftEdit::Undo, "", cx);
                    });
                }),
            };
            let toast = self.toasts.update(cx, |t, cx| {
                t.show(Ic::Check, text, Some(act), Some(UNDO_ONE), true, cx)
            });
            if let Some(old) = self.edit_toasts.insert(id, toast) {
                self.toasts.update(cx, |t, cx| t.dismiss(old, cx));
            }
        }
        self.backend.send(
            Intent::EditDraft {
                id,
                version: base.version,
                op,
                edit: e,
            },
            cx,
        );
        true
    }

    /// Edit `op` went out with `version` (the core sends a draft's edits one after another).
    pub fn edit_sent(&mut self, op: u64, version: i32) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.op == op) {
            p.sent_at = Some(version);
        }
    }

    /// Edit `op` is answered: the server's copy (already set) has it.
    pub fn edit_done(&mut self, op: u64, cx: &mut Context<Self>) {
        let before = self.pending.len();
        self.pending.retain(|p| p.op != op);
        if self.pending.len() != before {
            self.tell_day(cx);
            cx.notify();
        }
    }

    /// The mock's answer: edit `op` becomes part of its draft (version + 1).
    pub fn edit_commit(&mut self, op: u64, cx: &mut Context<Self>) {
        let Some(i) = self.pending.iter().position(|p| p.op == op) else {
            return;
        };
        let p = self.pending.remove(i);
        if let Some(d) = self.drafts.iter_mut().find(|d| d.id == p.id)
            && let Ok(mut next) = edit::apply(d, &p.edit, self.undo_to.get(&p.id))
        {
            next.version = d.version + 1;
            *d = next;
        }
        cx.notify();
    }

    /// The edits of draft `id` did not go through: the card goes back to the server's copy; `message` (None when
    /// the core says why itself) is shown.
    pub fn edit_failed(&mut self, id: i64, message: Option<String>, cx: &mut Context<Self>) {
        self.pending.retain(|p| p.id != id);
        // In its undo window the confirm would log other numbers than the person saw: the card comes back.
        if matches!(
            self.held_intent(id),
            Some(Intent::ConfirmDraft { .. } | Intent::ConfirmDrafts { .. })
        ) {
            self.release(id, cx);
            self.focus.set(Some(id));
        }
        self.tell_day(cx);
        cx.notify();
        if let Some(m) = message {
            let text = tf!("Не сохранилось: {m}", "Not saved: {m}");
            self.toasts.update(cx, |t, cx| {
                t.show(Ic::CircleX, text, None, None, false, cx);
            });
        }
    }

    /// «Нашлось» puts the card of draft `id` on top the next time it draws: the person comes from the draft itself,
    /// a notification or «Сегодня», or something happened to it that they should see.
    pub fn focus(&self, id: i64) {
        self.focus.set(Some(id));
    }

    /// «Разбить на дни»: draft `id` goes over `days` (1: one meal).
    pub fn set_split(&mut self, id: i64, days: u32, cx: &mut Context<Self>) {
        if let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) {
            d.split_days = days;
            cx.notify();
        }
    }

    /// The draft of [`InboxStore::focus`] once it is in the list; asked for once.
    pub fn take_focus(&self) -> Option<i64> {
        let id = self.focus.get()?;
        (self.drafts.iter().any(|d| d.id == id) && !self.is_held(id)).then(|| {
            self.focus.set(None);
            id
        })
    }

    /// kcal saved since the person came to «Нашлось» (with what waits in an undo window).
    pub fn logged_kcal(&self) -> i64 {
        self.logged.values().sum()
    }

    /// Toast `id` tells of the inbox's own cards: «Нашлось» says it in its header, next to «Вернуть».
    pub fn says(&self, id: u64) -> bool {
        self.held.iter().any(|h| h.toast == id)
            || self.edit_toasts.values().any(|t| *t == id)
            || self.undone_toast == Some(id)
    }

    /// The last thing done to a card that can still be taken back: what it was and the way back. The newest first,
    /// also while its toast waits behind older ones.
    pub fn last_undo(&self, toasts: &Toasts) -> Option<(SharedString, crate::components::Action)> {
        self.held
            .iter()
            .map(|h| h.toast)
            .chain(self.edit_toasts.values().copied())
            .filter_map(|id| toasts.get(id))
            .max_by_key(|t| t.id)
            .and_then(|t| Some((t.text.clone(), t.action.as_ref()?.run.clone())))
    }

    /// Draft `id` waits in an undo window (confirmed, saved or rejected, not sent yet), here or on «Сегодня».
    pub fn is_held(&self, id: i64) -> bool {
        self.taken.contains(&id) || self.held.iter().any(|h| h.ids.contains(&id))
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
        self.tell_day(cx);
        cx.notify();
    }

    /// «Сегодня» shows what waits in an undo window here as if it was decided there: a confirmed draft counts and its row
    /// says «Записано», a rejected one is gone ([`TodayStore::hold_elsewhere`]).
    fn tell_day(&self, cx: &mut Context<Self>) {
        let mut held = vec![];
        for h in &self.held {
            let confirm = matches!(
                h.intent,
                Intent::ConfirmDraft { .. } | Intent::ConfirmDrafts { .. }
            );
            for id in &h.ids {
                let draft = self
                    .drafts
                    .iter()
                    .find(|d| confirm && d.id == *id)
                    .map(|d| self.shown(d))
                    .and_then(|d| crate::live::map::day_drafts(&[d], self.today).pop());
                held.push((*id, draft));
            }
        }
        self.day.update(cx, |t, cx| t.hold_elsewhere(held, cx));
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
    /// «Записать все» again. The card keeps «Черновик обновился — проверь» until it is confirmed.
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

    /// What «Записать все» takes now: the visible drafts of §9.12, a STALE one once looked at.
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
        // The draft leaves: the «Отменить» of its last instant edit has nothing left to undo.
        for id in &ids {
            if let Some(t) = self.edit_toasts.remove(id) {
                self.toasts.update(cx, |ts, cx| ts.dismiss(t, cx));
            }
        }
        let toast = self.toasts.update(cx, |t, _| t.reserve());
        if matches!(
            intent,
            Intent::ConfirmDraft { .. } | Intent::ConfirmDrafts { .. }
        ) {
            for id in &ids {
                let kcal = self
                    .shown_draft(*id)
                    .and_then(|d| Some(d.proposal?.kcal))
                    .unwrap_or(0);
                self.logged.insert(*id, kcal);
            }
        }
        self.held.push(Held {
            key,
            ids,
            intent,
            toast,
        });
        self.tell_day(cx);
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
        // «Сегодня» counts what was confirmed here at once, as if it was confirmed there; its rows go.
        let confirmed: Vec<Draft> = match h.intent {
            Intent::ConfirmDraft { .. } | Intent::ConfirmDrafts { .. } => self
                .drafts
                .iter()
                .filter(|d| h.ids.contains(&d.id))
                .map(|d| self.shown(d))
                .collect(),
            _ => vec![],
        };
        let counted = crate::live::map::day_drafts(&confirmed, self.today);
        self.day
            .update(cx, |t, cx| t.count_sent(&h.ids, counted, cx));
        self.tell_day(cx);
        self.drop_sent(&h.ids);
        self.backend.send(h.intent, cx);
        cx.notify();
        // Sent before its toast ended (a flush): its «Отменить» has nothing left to undo.
        self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
    }

    /// «Отменить» / «Вернуть»: the cards come back, nothing was sent; the toast goes.
    pub fn undo(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.held.iter().position(|h| h.key == key) {
            let h = self.held.remove(i);
            for id in &h.ids {
                self.logged.remove(id);
            }
            self.tell_day(cx);
            cx.notify();
            self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
        }
    }

    /// Takes draft `id` back out of its undo window («Отменить» on its row of «Сегодня», an edit the server refused);
    /// the others of a «Записать все» stay in it.
    pub fn release(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(h) = self.held.iter_mut().find(|h| h.ids.contains(&id)) else {
            return;
        };
        if h.ids.len() == 1 {
            let key = h.key;
            return self.undo(key, cx);
        }
        h.ids.retain(|x| *x != id);
        if let Intent::ConfirmDrafts { items } = &mut h.intent {
            items.retain(|i| i.0 != id);
        }
        let (ids, toast) = (h.ids.clone(), h.toast);
        self.logged.remove(&id);
        let kcal: i64 = ids.iter().filter_map(|i| self.logged.get(i)).sum();
        let text = logged_text(ids.len(), kcal);
        self.toasts.update(cx, |t, cx| t.retell(toast, text, cx));
        self.tell_day(cx);
        cx.notify();
    }

    /// The person left «Нашлось»: what is saved from now on counts anew.
    pub fn forget_logged(&mut self) {
        self.logged.clear();
    }

    /// Sends every held action now and takes their toasts away: the app goes to the background or the person
    /// navigates away.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<u64> = self.held.iter().map(|h| h.key).collect();
        for k in keys {
            self.commit(k, cx);
        }
    }

    /// «Записать» on a card.
    pub fn confirm(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(d) = self.shown_draft(id).filter(|d| d.confirmable()) else {
            return;
        };
        if self.is_held(id) {
            return;
        }
        let answer = d.question.as_ref().and_then(|q| q.selected());
        let text = d.done(t!("Записал", "Logged"));
        self.hold(
            vec![id],
            Intent::ConfirmDraft {
                id,
                version: d.version,
                answer,
            },
            Ic::Check,
            text,
            t!("Отменить", "Undo"),
            UNDO_ONE,
            cx,
        );
    }

    /// «Сохранить правку» of an EDIT draft (a correction of a saved meal, §9.12): the same undo window as a
    /// confirm; `ConfirmDraft` applies the edit to the meal when the toast ends.
    pub fn save_edit(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(d) = self
            .shown_draft(id)
            .filter(|d| matches!(d.status, Status::Edit { .. }))
        else {
            return;
        };
        if d.proposal.is_none() || self.is_held(id) {
            return;
        }
        let text = d.done(t!("Поправил", "Fixed"));
        self.hold(
            vec![id],
            Intent::ConfirmDraft {
                id,
                version: d.version,
                answer: None,
            },
            Ic::Check,
            text,
            t!("Отменить", "Undo"),
            UNDO_ONE,
            cx,
        );
    }

    /// «Записать все».
    pub fn confirm_all(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.confirmable_all() else {
            return;
        };
        let ids: Vec<i64> = all.items.iter().map(|i| i.0).collect();
        let text = logged_text(ids.len(), all.kcal);
        self.hold(
            ids,
            Intent::ConfirmDrafts { items: all.items },
            Ic::Check,
            text,
            t!("Отменить", "Undo"),
            UNDO_ALL,
            cx,
        );
    }

    /// Confirms exactly these drafts with the window of «Записать все» (the «Повторить» of a partial failure);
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
                let text = logged_text(picked.len(), kcal);
                self.hold(
                    picked.iter().map(|d| d.id).collect(),
                    Intent::ConfirmDrafts { items },
                    Ic::Check,
                    text,
                    t!("Отменить", "Undo"),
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
        // The failed one is what to look at now.
        self.focus.set(ids.first().copied());
        for (mut d, err) in failed {
            self.logged.remove(&d.id);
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
            label: t!("Повторить", "Retry").into(),
            run: Rc::new(move |_, cx| {
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
                let _ = this.update(cx, |s, cx| s.confirm_ids(&ids, cx));
            }),
        };
        let text = tf!(
            "Записал {} · {} не вышло",
            "Logged {} · {} failed",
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
    /// «Записать» confirms the new version.
    pub fn mark_stale(&mut self, mut fresh: Draft, before_kcal: i64, cx: &mut Context<Self>) {
        fresh.stale_before = Some(before_kcal);
        fresh.confirm_error = None;
        // Changed again: it needs a new look before «Записать все» takes it.
        self.stale_seen.remove(&fresh.id);
        self.logged.remove(&fresh.id);
        self.focus.set(Some(fresh.id));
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
            RejectReason::NotFood if photos == 0 => t!("Не еда — убрал", "Not food — removed"),
            RejectReason::NotFood => t!(
                "Не еда — убрал. Это фото больше не загружу",
                "Not food — removed. I won't upload this photo again"
            ),
            RejectReason::NotMine => t!("Не моё — убрал", "Not mine — removed"),
            RejectReason::Duplicate => t!("Уже записано — убрал", "Already logged — removed"),
            RejectReason::Other => t!("Убрал черновик", "Draft removed"),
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
            t!("Вернуть", "Undo"),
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
            t!("Чек удалён", "Receipt deleted")
        } else {
            t!("Убрал из «Нашлось»", "Removed from Found")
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
            t!("Вернуть", "Undo"),
            UNDO_ONE,
            cx,
        );
    }

    /// An answer chip: with its patch the answer is applied at once (ADR-0004); without one the AI re-runs with
    /// the answer (the card goes to PROCESSING).
    pub fn answer(&mut self, id: i64, option: usize, cx: &mut Context<Self>) {
        if self.instant
            && let Some(d) = self.shown_draft(id)
            && d.status == Status::Ready
            && let Some(q) = d.question.as_ref()
            && let (Some(i), Some(label)) = (q.instant(option), q.options.get(option))
        {
            let e = DraftEdit::Answer {
                option,
                label: label.clone(),
                patch: i.patch.clone(),
            };
            let what = lower_first(label);
            if self.edit(id, e, &what, cx) {
                return;
            }
        }
        let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) else {
            return;
        };
        let version = d.version;
        if let Some(q) = d.question.as_mut() {
            q.chosen = Some(option);
        }
        d.status = Status::Processing {
            status_line: t!("Пересчитываю…", "Recalculating…").into(),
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

    /// A refinement chip: with its patch it is applied at once (ADR-0004), else the AI re-runs with its words.
    pub fn refine(&mut self, id: i64, index: usize, cx: &mut Context<Self>) {
        if self.instant
            && let Some(d) = self.shown_draft(id)
            && d.editable()
            && let (Some(i), Some(label)) = (d.instant(index), d.refinements.get(index))
        {
            let e = DraftEdit::Chip {
                label: label.clone(),
                patch: i.patch.clone(),
            };
            let what = lower_first(label);
            if self.edit(id, e, &what, cx) {
                return;
            }
        }
        let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) else {
            return;
        };
        let version = d.version;
        d.status = Status::Processing {
            status_line: t!("Пересчитываю…", "Recalculating…").into(),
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

/// «Записал 3 приёма · 1 278 ккал».
fn logged_text(n: usize, kcal: i64) -> String {
    tf!(
        "Записал {} · {}",
        "Logged {} · {}",
        fmt::count(n as i64, fmt::words::MEALS),
        fmt::kcal(kcal as f64)
    )
}

/// «Со сметаной +50 г» → «со сметаной +50 г» (inside a sentence).
pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------- today

/// Water the person added or took back in the app (S17's card, S19, S31, the toast's «Убрать»), emitted before
/// the total changes: «Вода» keeps its list of the day in step with these without asking the server, and asks
/// (`LoadWater`) when the total moves for any other reason.
#[derive(Clone, Debug, PartialEq)]
pub enum WaterChange {
    /// ml, and the container it was poured from (ADR-0005).
    Added(i64, Option<crate::screens::water::model::Poured>),
    Removed(i64),
}

/// How long S17's pull to refresh waits for `GetDay` before it gives up the spinner.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a sent draft stays counted when nobody says how it ended. The live backend always says (an answer, a
/// failure, also after the retries of an instant edit before the confirm), so this only cleans up after a lost one.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(300);

/// How long an answered «Записать все» waits for the `GetDay` with its meals before it asks for the day again.
const DAY_AGAIN: Duration = Duration::from_secs(30);

/// Where a draft row of «Сегодня» stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    /// «черновик ждёт» / «нужен ответ».
    Waiting,
    /// «Записано, 290 ккал» with «Отменить»: its undo window is open, nothing was sent yet.
    Logged,
    /// Sent: the row closes.
    Leaving,
}

/// A draft confirmed on «Сегодня»: counted from the tap on, whatever flies or rolls on the screen.
struct Logged {
    draft: crate::model::day::DayDraft,
    /// Its place among the rows.
    index: usize,
    stage: Stage,
    /// The meals the server made of it, once a `ConfirmDrafts` answered with their ids: the next `GetDay` has them.
    meals: Option<Vec<i64>>,
    /// The day was asked for again after that answer: whatever comes now is the truth, with those meals or without.
    asked: bool,
    /// The undo window, then the row's leaving and the wait for the server.
    task: Task<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Undo,
    /// `ConfirmDraft` went out; `counted` until its meal is on the day, `row` while the row closes.
    Sent {
        counted: bool,
        row: bool,
    },
}

pub struct TodayStore {
    pub day: Today,
    /// S17 was pulled down and waits for `GetDay` (the spinner on top).
    pub refreshing: bool,
    logged: Vec<Logged>,
    /// The drafts in an undo window of «Нашлось» ([`InboxStore`]): a confirmed one as it counts, None for one that is
    /// taken off (or has nothing to count).
    elsewhere: Vec<(i64, Option<crate::model::day::DayDraft>)>,
    /// (meal, draft): the meals made of drafts confirmed here, for the plate's segments ([`Key`]).
    ///
    /// [`Key`]: crate::model::day::Key
    seats: Vec<(i64, i64)>,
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
            logged: vec![],
            elsewhere: vec![],
            seats: vec![],
            refresh_timeout: None,
            backend,
            toasts,
        }
    }

    /// `GetDay` arrived (also the answer to a pull to refresh).
    pub fn set_day(&mut self, day: Today, cx: &mut Context<Self>) {
        // A `GetDay` may be ahead of the answer to a confirm: its meal is there already, not twice.
        let sent: Vec<(i64, i64)> = self
            .logged
            .iter()
            .filter(|l| matches!(l.stage, Stage::Sent { counted: true, .. }))
            .filter_map(|l| {
                let new = day.meals.iter().find(|m| {
                    m.kcal == l.draft.kcal
                        && l.draft.names(&m.title)
                        && !self.day.meals.iter().any(|x| x.id == m.id)
                })?;
                Some((new.id, l.draft.id))
            })
            .collect();
        // An answered draft counts until its meal is really there: this day may be older than the answer.
        let answered = self.logged.iter().filter_map(|l| {
            let meals = l.meals.as_ref()?;
            let here = meals.is_empty() || day.meals.iter().any(|m| meals.contains(&m.id));
            (here || l.asked).then(|| (l.draft.id, meals.clone()))
        });
        let answered: Vec<(i64, Vec<i64>)> = answered.collect();
        for (meal, draft) in sent {
            self.seats.push((meal, draft));
            self.uncount(draft);
        }
        for (draft, meals) in answered {
            self.seats.extend(meals.into_iter().map(|m| (m, draft)));
            self.uncount(draft);
        }
        self.day = day;
        self.refresh_ended(cx);
        cx.notify();
    }

    /// The day could not be read: the spinner of a pull ends, what is on screen stays.
    pub fn refresh_ended(&mut self, cx: &mut Context<Self>) {
        self.refresh_timeout = None;
        if std::mem::take(&mut self.refreshing) {
            cx.notify();
        }
    }

    /// What waits in an undo window of «Нашлось» (a draft opened from here is decided there): the confirmed count here
    /// too, the rejected leave.
    fn hold_elsewhere(
        &mut self,
        held: Vec<(i64, Option<crate::model::day::DayDraft>)>,
        cx: &mut Context<Self>,
    ) {
        if self.elsewhere != held {
            self.elsewhere = held;
            cx.notify();
        }
    }

    /// Draft `id` waits in an undo window of «Нашлось»: [`InboxStore::release`] takes it back.
    pub fn held_elsewhere(&self, id: i64) -> bool {
        self.elsewhere.iter().any(|e| e.0 == id)
    }

    /// Those of them that count: confirmed, and still a draft of the day.
    fn counted_elsewhere(&self) -> impl Iterator<Item = &crate::model::day::DayDraft> {
        self.elsewhere
            .iter()
            .filter_map(|e| e.1.as_ref())
            .filter(|d| self.day.drafts.iter().any(|x| x.id == d.id))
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

    /// Whether a confirmed draft still counts by itself: the server's day does not have its meal yet. In the undo
    /// window that needs the draft to be there (it may be confirmed elsewhere meanwhile).
    fn counts(&self, l: &Logged) -> bool {
        match l.stage {
            Stage::Undo => self.day.drafts.iter().any(|d| d.id == l.draft.id),
            Stage::Sent { counted, .. } => counted,
        }
    }

    /// The confirmed drafts that count on top of the day's meals.
    pub fn logged(&self) -> Vec<crate::model::day::DayDraft> {
        self.logged
            .iter()
            .filter(|l| self.counts(l))
            .map(|l| &l.draft)
            .chain(self.counted_elsewhere())
            .cloned()
            .collect()
    }

    /// The plate as it stands: the server's day and what was confirmed here since.
    pub fn plate(&self) -> crate::model::day::Plate {
        let mut plate = self.day.plate;
        plate.eaten += self.logged().iter().map(|d| d.kcal).sum::<i64>();
        plate
    }

    /// The macros as they stand, with those of what was confirmed since.
    pub fn macros(&self) -> Vec<crate::model::day::MacroMeter> {
        let mut meters = self.day.macros.clone();
        for d in self.logged() {
            crate::model::day::add_macros(&mut meters, &d.macros, self.day.day_progress);
        }
        meters
    }

    /// The draft a meal was made of here.
    pub fn seat(&self, meal: i64) -> Option<i64> {
        self.seats.iter().find(|s| s.0 == meal).map(|s| s.1)
    }

    /// The day's draft rows in order: the waiting ones, the confirmed ones in their undo window, those leaving.
    pub fn rows(&self) -> Vec<(crate::model::day::DayDraft, RowState)> {
        let mut rows: Vec<_> = self
            .day
            .drafts
            .iter()
            .filter_map(|d| {
                let l = self.logged.iter().find(|l| l.draft.id == d.id);
                match l.map(|l| l.stage) {
                    None => match self.elsewhere.iter().find(|e| e.0 == d.id) {
                        None => Some((d.clone(), RowState::Waiting)),
                        Some((_, held)) => Some((held.clone()?, RowState::Logged)),
                    },
                    Some(Stage::Undo) => Some((l?.draft.clone(), RowState::Logged)),
                    Some(Stage::Sent { .. }) => None,
                }
            })
            .collect();
        for l in &self.logged {
            if let Stage::Sent { row: true, .. } = l.stage {
                rows.insert(
                    l.index.min(rows.len()),
                    (l.draft.clone(), RowState::Leaving),
                );
            }
        }
        rows
    }

    /// The drafts confirmed here or in «Нашлось» whose meals are not on the day yet: nobody else shows them.
    pub fn taken(&self) -> Vec<i64> {
        self.logged
            .iter()
            .filter(|l| !matches!(l.stage, Stage::Sent { counted: false, .. }))
            .map(|l| l.draft.id)
            .collect()
    }

    /// Those of them that went out.
    pub fn sent(&self) -> Vec<i64> {
        self.logged
            .iter()
            .filter(|l| matches!(l.stage, Stage::Sent { counted: true, .. }))
            .map(|l| l.draft.id)
            .collect()
    }

    /// The day's drafts minus those confirmed here.
    pub fn visible_drafts(&self) -> Vec<crate::model::day::DayDraft> {
        self.rows()
            .into_iter()
            .filter(|r| r.1 == RowState::Waiting)
            .map(|r| r.0)
            .collect()
    }

    /// «✓ ≈ 290» on a draft row: counted at once; the row says «Записано» with «Отменить» until the undo window
    /// ends, then `ConfirmDraft` goes out.
    pub fn confirm_draft(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.logged.iter().any(|l| l.draft.id == id) || self.held_elsewhere(id) {
            return;
        }
        let Some(index) = self.day.drafts.iter().position(|d| d.id == id) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_ONE).await;
            let _ = this.update(cx, |s, cx| s.send_logged(id, cx));
        });
        self.logged.push(Logged {
            draft: self.day.drafts[index].clone(),
            index,
            stage: Stage::Undo,
            meals: None,
            asked: false,
            task,
        });
        cx.notify();
    }

    /// «Нашлось» sent the drafts `ids` (their undo window ended there): their rows go, and `confirmed`, those of today
    /// that were confirmed, count until the server's day has their meals.
    pub fn count_sent(
        &mut self,
        ids: &[i64],
        confirmed: Vec<crate::model::day::DayDraft>,
        cx: &mut Context<Self>,
    ) {
        let reduce = crate::design::look(cx).reduce_motion;
        let rows: Vec<i64> = self.rows().iter().map(|r| r.0.id).collect();
        self.day.drafts.retain(|d| !ids.contains(&d.id));
        for draft in confirmed {
            if self.logged.iter().any(|l| l.draft.id == draft.id) {
                continue;
            }
            let task = Self::wait_for_answer(draft.id, cx);
            let index = rows.iter().position(|id| *id == draft.id);
            self.logged.push(Logged {
                draft,
                index: index.unwrap_or(0),
                stage: Stage::Sent {
                    counted: true,
                    row: index.is_some() && !reduce,
                },
                meals: None,
                asked: false,
                task,
            });
        }
        cx.notify();
    }

    /// The row of the sent draft `id` closes; without an answer it counts no more after a while.
    fn wait_for_answer(id: i64, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::design::LEAVE).await;
            let _ = this.update(cx, |s, cx| {
                s.logged.retain_mut(|l| match &mut l.stage {
                    Stage::Sent { counted, row } if l.draft.id == id => {
                        *row = false;
                        *counted
                    }
                    _ => true,
                });
                cx.notify();
            });
            let mut waited = Duration::ZERO;
            loop {
                cx.background_executor().timer(DAY_AGAIN).await;
                waited += DAY_AGAIN;
                let gone = this.update(cx, |s, cx| {
                    let Some(l) = s.logged.iter_mut().find(|l| l.draft.id == id) else {
                        return true;
                    };
                    // Saved, but the day with its meal did not come: asked for again, the number stays.
                    if l.meals.is_some() {
                        l.asked = true;
                        s.backend.send(Intent::LoadToday, cx);
                        return false;
                    }
                    if waited < CONFIRM_TIMEOUT {
                        return false;
                    }
                    // This runs inside the draft's own task: let it finish instead of cancelling it.
                    std::mem::replace(&mut l.task, Task::ready(())).detach();
                    s.confirm_failed(id, cx);
                    true
                });
                if gone.unwrap_or(true) {
                    return;
                }
            }
        })
    }

    /// Another account, another day of the mock: nothing is on its way here.
    pub fn forget_logged(&mut self) {
        self.logged.clear();
        self.elsewhere.clear();
        self.seats.clear();
    }

    /// «Отменить» on the row: the draft waits again, nothing was sent.
    pub fn undo_draft(&mut self, id: i64, cx: &mut Context<Self>) {
        self.logged
            .retain(|l| l.draft.id != id || l.stage != Stage::Undo);
        cx.notify();
    }

    /// The undo window of draft `id` ended.
    fn send_logged(&mut self, id: i64, cx: &mut Context<Self>) {
        let reduce = crate::design::look(cx).reduce_motion;
        let Some(l) = self
            .logged
            .iter_mut()
            .find(|l| l.draft.id == id && l.stage == Stage::Undo)
        else {
            return;
        };
        l.stage = Stage::Sent {
            counted: true,
            row: !reduce,
        };
        let version = l.draft.version;
        let task = Self::wait_for_answer(id, cx);
        // This runs inside the window's own task: let it finish instead of cancelling it.
        std::mem::replace(&mut l.task, task).detach();
        self.day.drafts.retain(|d| d.id != id);
        self.backend.send(
            Intent::ConfirmDraft {
                id,
                version,
                answer: None,
            },
            cx,
        );
        cx.notify();
    }

    /// The app goes to the background or the person navigates away: what waits in its undo window is sent now, as
    /// «Нашлось» does (§9.12).
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self
            .logged
            .iter()
            .filter(|l| l.stage == Stage::Undo)
            .map(|l| l.draft.id)
            .collect();
        for id in ids {
            self.send_logged(id, cx);
        }
    }

    /// `ConfirmDraft` was answered: `meals` (those of today) are on the day at once, before the next `GetDay`; the
    /// draft stops counting by itself.
    pub fn confirmed(
        &mut self,
        id: i64,
        meals: Vec<crate::model::day::MealRow>,
        cx: &mut Context<Self>,
    ) {
        let counted = self
            .logged
            .iter()
            .find(|l| l.draft.id == id && self.counts(l))
            .map(|l| l.draft.macros);
        for m in meals {
            self.seats.push((m.id, id));
            if self.day.meals.iter().any(|x| x.id == m.id) {
                continue;
            }
            // The answer's meals carry no macros here: the draft's stay until the next `GetDay`.
            if let Some(add) = counted {
                let pace = self.day.day_progress;
                crate::model::day::add_macros(&mut self.day.macros, &add, pace);
            }
            self.day.plate.eaten += m.kcal;
            self.day.meals.push(m);
        }
        self.day.meals.sort_by_key(|m| (m.at, m.id));
        self.uncount(id);
        cx.notify();
    }

    /// A `ConfirmDrafts` was answered: draft `id` became `meals`. They are not told here, so it counts until the next
    /// `GetDay` brings them.
    pub fn answered(&mut self, id: i64, meals: &[i64]) {
        if let Some(l) = self.logged.iter_mut().find(|l| l.draft.id == id) {
            l.meals = Some(meals.to_vec());
        }
    }

    fn uncount(&mut self, id: i64) {
        self.logged.retain_mut(|l| match &mut l.stage {
            Stage::Sent { counted, row } if l.draft.id == id => {
                *counted = false;
                *row
            }
            _ => true,
        });
    }

    /// `ConfirmDraft` of `id` did not go in: the draft counts no more (its row comes back with the inbox).
    pub fn confirm_failed(&mut self, id: i64, cx: &mut Context<Self>) {
        let n = self.logged.len();
        self.logged
            .retain(|l| l.draft.id != id || l.stage == Stage::Undo);
        if self.logged.len() != n {
            cx.notify();
        }
    }

    /// «+250 мл»: added at once, «Убрать» takes it back.
    pub fn add_water(&mut self, ml: i32, cx: &mut Context<Self>) {
        self.add_water_from(ml, None, cx);
    }

    /// The same from one of the person's containers (ADR-0005): `AddWater(ml, container_id, fraction)`, the toast
    /// «+750 мл · Зелёная бутылка».
    pub fn add_water_from(
        &mut self,
        ml: i32,
        poured: Option<crate::screens::water::model::Poured>,
        cx: &mut Context<Self>,
    ) {
        self.day.water.ml += ml as i64;
        cx.emit(WaterChange::Added(ml as i64, poured.clone()));
        cx.notify();
        let text = match &poured {
            Some(p) => format!("+{} · {}", fmt::ml(ml as i64), p.name),
            None => format!("+{}", fmt::ml(ml as i64)),
        };
        match poured {
            Some(p) => self.backend.send(
                Intent::Water(crate::screens::water::containers::WaterIntent::Pour {
                    ml,
                    container_id: p.container_id,
                    fraction: p.fraction,
                }),
                cx,
            ),
            None => self.backend.send(Intent::AddWater { ml }, cx),
        }
        let toast = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let used = Cell::new(false);
        let act = ToastAction {
            label: t!("Убрать", "Remove").into(),
            run: Rc::new(move |_, cx| {
                // Once: a second tap would take another glass.
                if used.replace(true) {
                    return;
                }
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast, cx));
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
            t.show_as(
                toast,
                Ic::GlassWater,
                text,
                Some(act),
                Some(TOAST_INFO),
                false,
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
    /// The person's water containers (ADR-0005; S31, S43–S45 and the buttons of S17 / S19).
    pub containers: Entity<crate::screens::water::containers::ContainerStore>,
    /// «Свой сервер» and the invite entry of S01 (ADR-0002).
    pub server: Entity<crate::screens::entry::server::ServerStore>,
    /// S41 «Что приготовить»: the remainder, the purchases, the thread of asks and answers.
    pub recipe: Entity<crate::screens::recipe::store::RecipeStore>,
    /// «Сообщить о проблеме», the admin's reports, the tour (ADR-0006; S46–S48).
    pub feedback: Entity<crate::screens::feedback::store::FeedbackStore>,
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
            containers: self.containers.downgrade(),
            server: self.server.downgrade(),
            recipe: self.recipe.downgrade(),
            feedback: self.feedback.downgrade(),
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
    pub containers: WeakEntity<crate::screens::water::containers::ContainerStore>,
    pub server: WeakEntity<crate::screens::entry::server::ServerStore>,
    pub recipe: WeakEntity<crate::screens::recipe::store::RecipeStore>,
    pub feedback: WeakEntity<crate::screens::feedback::store::FeedbackStore>,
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
    let today = cx.new(|_| TodayStore::new(day, backend.clone(), toasts.clone()));
    let inbox = cx.new(|cx| {
        InboxStore::new(
            today_date,
            backend.clone(),
            toasts.clone(),
            today.clone(),
            cx,
        )
    });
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
    let containers = cx.new(|_| {
        crate::screens::water::containers::ContainerStore::new(
            backend.clone(),
            toasts.clone(),
            today.clone(),
        )
    });
    let server = cx
        .new(|_| crate::screens::entry::server::ServerStore::new(backend.clone(), toasts.clone()));
    let recipe = cx.new(|_| crate::screens::recipe::store::RecipeStore::new(backend.clone()));
    let feedback = cx.new(|_| {
        crate::screens::feedback::store::FeedbackStore::new(backend.clone(), toasts.clone())
    });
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
        containers,
        server,
        recipe,
        feedback,
    }
}

#[cfg(test)]
mod tests;
