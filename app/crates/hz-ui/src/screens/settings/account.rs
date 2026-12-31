//! The account store of the entry, onboarding, settings and admin screens (DESIGN.md S02–S12, S32–S36): what the
//! person agreed to, their profile and targets, the Telegram key being typed, the device settings, what the
//! onboarding has done and, for administrators, the people and the server ([`super::model`]).
//!
//! The screens observe [`AccountStore`] and call its methods. What needs the core goes out as
//! `Intent::Account(`[`AccountIntent`]`)` through the shared [`Backend`] (the access check and the sign-out as the
//! shared `Intent::CheckAccess` and `Intent::SignOut`); the wiring step answers with the methods below
//! ([`AccountStore::access_checked`], [`AccountStore::link_previewed`], [`AccountStore::profile_saved`], …) and
//! moves the route guard with `Session::set_gate`, as for every other screen. The store watches the guard itself:
//! leaving «Ждём доступа» for the app shows «Доступ открыт», however the approval arrived. [`AccountStore::load`]
//! puts a whole account in (a session restored, the gallery's next screen); [`super::mock`] has the design's.

use std::rc::Rc;

use gpui::{Context, Entity, EventEmitter, SharedString, Subscription, Task, WeakEntity};
use hz_core::{
    platform::{NotifyAccess, PhotoAccess},
    storage::{HealthSettings, ReminderSettings},
};
use jiff::civil::Date;

pub use super::model::*;
use crate::{
    design::{ThemeChoice, UNDO_ONE},
    fmt::{self, count, words},
    icons::Ic,
    stores::{Backend, Gate, Intent, LoadError, Session, ToastAction, Toasts},
};

/// Everything the account screens ask of the core (besides the shared `Intent::CheckAccess`, `GetMe`, and
/// `Intent::SignOut`, which forgets the tokens and calls `Settings::forget_person`).
#[derive(Clone, Debug, PartialEq)]
pub enum AccountIntent {
    /// `SetConsent(ai_photos)`.
    SetConsent {
        on: bool,
    },
    /// A step of the onboarding is behind (done or skipped), remembered on the device: the route guard of the next
    /// cold start picks the step after it, and a skipped consent lets the person through (limited mode).
    StepDone {
        step: Step,
        finished: bool,
    },
    /// `LinkTelegram(code, confirm)`: the preview first, then the transfer.
    LinkTelegram {
        code: String,
        confirm: bool,
    },
    /// `photos.request`, then auto-import from today when granted.
    RequestPhotos,
    /// `photos.manage_limited`.
    ManageLimitedPhotos,
    /// `app.open_settings`.
    OpenSystemSettings,
    SetAutoImport {
        on: bool,
    },
    /// «Удалять фото записанных приёмов из галереи».
    SetGalleryCleanup {
        on: bool,
    },
    /// `health.request` with these scopes.
    RequestHealth {
        settings: HealthSettings,
    },
    /// Settings → Здоровье.
    SetHealth {
        settings: HealthSettings,
        weight_from_health: bool,
    },
    /// Android without Health Connect: its page in the store.
    InstallHealthConnect,
    /// `notify.request`, then `notify.schedule` of `reminders::plan` with these settings.
    RequestNotifications {
        reminders: ReminderSettings,
    },
    /// Every change of S33 re-plans (`reminders::plan` → `notify.schedule`).
    SaveReminders {
        reminders: ReminderSettings,
    },
    /// `PreviewTargets` of the wizard's draft.
    PreviewTargets {
        profile: Profile,
    },
    /// `UpdateProfile`, then `SetManualTargets` when the person typed their own numbers (a profile save replaces
    /// manual targets, so the order matters).
    SaveProfile {
        profile: Profile,
        manual: Option<ManualTargets>,
    },
    /// `UpdateMe.timezone`; None: as on the phone.
    SetTimezone {
        iana: Option<String>,
    },
    /// `UpdateMe(auto_confirm_set, hours)`; 0 = never.
    SetAutoConfirm {
        hours: u32,
    },
    /// Settings → Тема, remembered on the device.
    SaveTheme {
        theme: ThemeChoice,
    },
    /// Settings → «Язык / Language»: remembered on the device, and the server told (`UpdateMe.locale`).
    SaveLanguage {
        choice: hz_core::i18n::LanguageChoice,
    },
    /// `DeleteAccount(confirm = true)`, then sign out.
    DeleteAccount,
    OpenUrl {
        url: String,
    },
    /// `ListUsers` + `GetSystemStatus`.
    LoadAdmin,
    /// `SetAccess` (sent when its undo window ends).
    SetAccess {
        user_id: i64,
        access: Access,
    },
    /// S32 / S34: what the account holds on the server (meals, photos, receipts) is counted again («Повторить»).
    LoadSummary,
    /// `PublishAnnouncement(text, telegram)`.
    Publish {
        text: String,
        telegram: bool,
    },
    /// S35 of a server in local mode: `ListInvites` (the open ones).
    LoadInvites,
    /// «Создать»: `CreateInvite(display_name, admin, for_user_id)`; the code comes back once. `whom`: a new person,
    /// or a new login into the administrator's own account (S35 «Новый вход для себя»: `for_user_id`).
    CreateInvite {
        name: String,
        admin: bool,
        whom: InviteFor,
    },
    /// «Отозвать», once its undo window is over: `RevokeInvite(invite_id)`.
    RevokeInvite {
        id: i64,
    },
    /// «Поделиться ссылкой»: the system share sheet with this text.
    ShareInvite {
        text: String,
    },
}

/// What a screen waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    Access,
    Consent,
    Link,
    Photos,
    Health,
    Notifications,
    Profile,
    Delete,
    Publish,
    Invite,
}

/// Answers the screens act on (they navigate; the store already holds the new state).
#[derive(Clone, Debug, PartialEq)]
pub enum AccountEvent {
    ConsentSaved { on: bool },
    Linked,
    PhotosAnswered(PhotoAccess),
    HealthAnswered,
    NotificationsAnswered,
    TargetsPreviewed,
    ProfileSaved,
    Published,
    InviteCreated,
    Failed(Busy),
}

/// The persistent part of the account: what the core loads (and the mock stages).
#[derive(Clone, Debug, PartialEq)]
pub struct AccountData {
    pub me: Me,
    pub profile: Profile,
    pub targets: Option<Targets>,
    pub settings: Settings,
    pub device: Device,
    pub onboarding: Onboarding,
    /// What the account holds on the server (S32, S34); None until it was counted.
    pub summary: Option<Summary>,
    pub admin: Option<Admin>,
    /// The local day the screens date things by.
    pub today: Date,
}

impl AccountData {
    /// Before anything is known (a fresh install): no consent, no profile, the onboarding ahead.
    pub fn empty(today: Date) -> Self {
        Self {
            me: Me {
                is_admin: false,
                telegram: None,
                ai_consent: false,
                auto_confirm_hours: 0,
                zone: Zone {
                    iana: "UTC".into(),
                    follows_phone: true,
                },
                targets_set: false,
            },
            profile: Profile::default(),
            targets: None,
            settings: Settings {
                auto_import: false,
                gallery_cleanup: false,
                gallery_deleted: 0,
                reminders: ReminderSettings::default(),
                health: HealthSettings::default(),
                theme: ThemeChoice::System,
                language: hz_core::i18n::LanguageChoice::System,
            },
            device: Device {
                os: Os::Desktop,
                flavor: Flavor::Auto,
                photos: PhotoAccess::NotDetermined,
                photos_visible: 0,
                photos_delete: false,
                notify: NotifyAccess::NotDetermined,
                health: HealthAvail::Unavailable,
                phone_zone: "UTC".into(),
                app_label: crate::i18n::app_name().into(),
                privacy_url: String::new(),
                telegram: true,
            },
            onboarding: Onboarding {
                active: true,
                done: vec![],
            },
            summary: None,
            admin: None,
            today,
        }
    }
}

/// A change of S35 in its undo window: an access (✓ / ✕, the access sheet) or a revoked invite. The window is the
/// time its toast is on screen: the toast may wait behind another undo toast (one at a time, §9.18), so the 6 s
/// start when it shows; the change goes out when they end, when the toast leaves the screen, or when the person
/// leaves S35 — and the toast goes with it.
struct Held {
    key: u64,
    change: HeldChange,
    toast: u64,
    /// Runs once the toast is on screen.
    timer: Option<Task<()>>,
    /// Watches the toasts until this one has shown and gone.
    _watch: Subscription,
}

enum HeldChange {
    Access {
        user_id: i64,
        access: Access,
    },
    /// The invite is off the list (back at `at` with «Отменить»); `RevokeInvite` goes out when the window ends.
    Revoke {
        invite: Invite,
        at: usize,
    },
}

pub struct AccountStore {
    pub me: Me,
    pub profile: Profile,
    pub targets: Option<Targets>,
    pub settings: Settings,
    pub device: Device,
    pub onboarding: Onboarding,
    /// What the account holds on the server; None while it is being counted (S34 shows no number it does not
    /// know).
    pub summary: Option<Summary>,
    /// The count failed: S34 says so, with «Повторить».
    pub summary_error: Option<LoadError>,
    pub admin: Option<Admin>,
    pub today: Date,
    pub wizard: Wizard,
    pub link: Link,
    /// What is out: each question waits for its own answer only (a Health dialog nobody answered must not hold the
    /// next steps of the onboarding).
    busy: Vec<Busy>,
    /// S35 of a server in local mode: the open invites (None until they are read).
    pub invites: Option<Vec<Invite>>,
    /// «Пригласить»: the form, and the invite just made (its code is shown once).
    pub invite_form: InviteForm,
    pub created: Option<CreatedInvite>,
    /// The dialog over S32.
    pub dialog: Option<SettingsDialog>,
    /// A quiet `GetMe` of S02 is out (the app came to the foreground): no toast unless the access opened.
    polling: bool,
    /// The route guard as last seen, to notice the access opening.
    gate: Gate,
    /// The Telegram key just opened the access: its toast is «Готово: 412 приёмов здесь», not «Доступ открыт».
    key_opened: bool,
    held: Vec<Held>,
    next_key: u64,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
    session: WeakEntity<Session>,
    _session: Subscription,
}

impl EventEmitter<AccountEvent> for AccountStore {}

impl AccountStore {
    pub fn new(
        today: Date,
        backend: Rc<dyn Backend>,
        toasts: Entity<Toasts>,
        session: &Entity<Session>,
        cx: &mut Context<Self>,
    ) -> Self {
        let d = AccountData::empty(today);
        let gate = session.read(cx).gate;
        let watch = cx.observe(session, |s, session, cx| {
            let gate = session.read(cx).gate;
            s.gate_moved(gate, cx);
        });
        Self {
            wizard: Wizard {
                draft: d.profile.clone(),
                ..Wizard::default()
            },
            me: d.me,
            profile: d.profile,
            targets: d.targets,
            settings: d.settings,
            device: d.device,
            onboarding: d.onboarding,
            summary: d.summary,
            summary_error: None,
            admin: d.admin,
            today: d.today,
            link: Link::default(),
            busy: vec![],
            invites: None,
            invite_form: InviteForm::default(),
            created: None,
            dialog: None,
            polling: false,
            gate,
            key_opened: false,
            held: vec![],
            next_key: 1,
            backend,
            toasts,
            session: session.downgrade(),
            _session: watch,
        }
    }

    /// Replaces everything with `data` (a session restored, the gallery's next screen); transient state is dropped.
    pub fn load(&mut self, data: AccountData, cx: &mut Context<Self>) {
        self.me = data.me;
        self.profile = data.profile;
        self.targets = data.targets;
        self.settings = data.settings;
        self.device = data.device;
        self.onboarding = data.onboarding;
        self.summary = data.summary;
        self.summary_error = None;
        self.admin = data.admin;
        self.today = data.today;
        self.wizard = Wizard {
            draft: self.profile.clone(),
            ..Wizard::default()
        };
        self.link = Link::default();
        self.busy.clear();
        self.invites = None;
        self.invite_form = InviteForm::default();
        self.created = None;
        self.dialog = None;
        self.polling = false;
        self.key_opened = false;
        // A new account starts from the guard as it is now: only a move after this can open its access.
        if let Some(s) = self.session.upgrade() {
            self.gate = s.read(cx).gate;
        }
        // Changes still held belong to the data that is replaced: dropped with their toasts, nothing is sent.
        let toasts: Vec<u64> = self.held.drain(..).map(|h| h.toast).collect();
        for id in toasts {
            self.toasts.update(cx, |t, cx| t.dismiss(id, cx));
        }
        cx.notify();
    }

    fn send(&self, intent: AccountIntent, cx: &mut Context<Self>) {
        self.backend.send(Intent::Account(intent), cx);
    }

    /// The core counted what the account holds on the server.
    pub fn set_summary(&mut self, summary: Summary, cx: &mut Context<Self>) {
        self.summary = Some(summary);
        self.summary_error = None;
        cx.notify();
    }

    /// The count did not come back: S34 shows why, with «Повторить»; the numbers seen before stay.
    pub fn summary_failed(&mut self, error: LoadError, cx: &mut Context<Self>) {
        self.summary_error = Some(error);
        cx.notify();
    }

    /// «Повторить» of the count.
    pub fn retry_summary(&mut self, cx: &mut Context<Self>) {
        if self.summary_error.take().is_some() {
            cx.notify();
        }
        self.send(AccountIntent::LoadSummary, cx);
    }

    fn info(&self, ic: Ic, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.toasts.update(cx, |t, cx| {
            t.info(ic, text, None, cx);
        });
    }

    /// An error toast (§9.18): it stays until the person taps it away («Понятно»), so a message about a failed
    /// call cannot vanish before it is read; the next toast replaces it.
    fn error(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        let toasts = self.toasts.downgrade();
        let id = self.toasts.update(cx, |t, _| t.reserve());
        let ok = ToastAction {
            label: t!("Понятно", "Got it").into(),
            run: Rc::new(move |_, cx| {
                let _ = toasts.update(cx, |t, cx| t.dismiss(id, cx));
            }),
        };
        self.toasts.update(cx, |t, cx| {
            t.show_as(id, Ic::CircleX, text, Some(ok), None, false, cx)
        });
    }

    pub fn is_busy(&self, b: Busy) -> bool {
        self.busy.contains(&b)
    }

    /// Nothing is out.
    pub fn is_idle(&self) -> bool {
        self.busy.is_empty()
    }

    fn start(&mut self, b: Busy, cx: &mut Context<Self>) -> bool {
        if self.is_busy(b) {
            return false;
        }
        self.busy.push(b);
        cx.notify();
        true
    }

    fn finish(&mut self, b: Busy) {
        self.busy.retain(|x| *x != b);
    }

    /// A failed call: the error toast says what the server said; the screen gets its buttons back.
    pub fn failed(&mut self, b: Busy, message: &str, cx: &mut Context<Self>) {
        let asked = self.is_busy(b);
        self.finish(b);
        match b {
            Busy::Link => {
                self.link.phase = LinkPhase::Failed(LinkError::Other(message.to_string()));
            }
            // A quiet check (the app back in the foreground) fails without a word: the person did not ask for it.
            Busy::Access if !asked => {}
            _ => self.error(message.to_string(), cx),
        }
        if b == Busy::Access {
            self.polling = false;
        }
        cx.emit(AccountEvent::Failed(b));
        cx.notify();
    }

    // ---- onboarding

    /// The step after the ones behind; Targets is skipped when an import brought the targets, Telegram on a server
    /// without a bot (no import key exists there).
    pub fn next_step(&self) -> Option<Step> {
        Step::ORDER.iter().copied().find(|s| {
            !self.onboarding.done.contains(s)
                && !(*s == Step::Targets && self.me.targets_set)
                && !(*s == Step::Telegram && !self.device.telegram)
        })
    }

    /// `step` is behind (done or skipped); returns the next one.
    pub fn complete(&mut self, step: Step, cx: &mut Context<Self>) -> Option<Step> {
        if !self.onboarding.done.contains(&step) {
            self.onboarding.done.push(step);
        }
        // Its question may still be out: the person went on without the answer.
        match step {
            Step::Photos => self.finish(Busy::Photos),
            Step::Health => self.finish(Busy::Health),
            Step::Notifications => self.finish(Busy::Notifications),
            _ => {}
        }
        let next = self.next_step();
        let finished = next.is_none();
        if finished {
            self.onboarding.active = false;
        }
        self.send(AccountIntent::StepDone { step, finished }, cx);
        cx.notify();
        next
    }

    // ---- access and consent

    /// S02 «Проверить ещё раз»: `GetMe` (the shared `Intent::CheckAccess`).
    pub fn check_access(&mut self, cx: &mut Context<Self>) {
        if self.start(Busy::Access, cx) {
            self.backend.send(Intent::CheckAccess, cx);
        }
    }

    /// The app came to the foreground on S02: the same `GetMe`, quietly (no busy button, no «Пока ждём»); one at a
    /// time, as iOS reports the activation twice.
    pub fn poll_access(&mut self, cx: &mut Context<Self>) {
        if !self.is_busy(Busy::Access) && !self.polling && self.gate == Gate::Pending {
            self.polling = true;
            self.backend.send(Intent::CheckAccess, cx);
        }
    }

    /// `GetMe` answered. An approval moves the gate on with the session (and the store shows «Доступ открыт» when
    /// it does, [`Self::gate_moved`]); still waiting says so only to the person who asked.
    pub fn access_checked(&mut self, approved: bool, cx: &mut Context<Self>) {
        let asked = self.is_busy(Busy::Access);
        self.finish(Busy::Access);
        self.polling = false;
        if !approved && asked {
            self.info(
                Ic::Hourglass,
                t!(
                    "Пока ждём: администратор ещё не ответил",
                    "Still waiting: the admin hasn't answered yet",
                ),
                cx,
            );
        }
        cx.notify();
    }

    /// The route guard moved. Out of «Ждём доступа» into the app: «Доступ открыт» — a check, the foreground poll, a
    /// push or anything else of the session's — unless the Telegram key opened it (that toast says «Готово…»).
    fn gate_moved(&mut self, gate: Gate, cx: &mut Context<Self>) {
        if gate == self.gate {
            return;
        }
        let opened = self.gate == Gate::Pending && matches!(gate, Gate::Consent | Gate::Ready);
        self.gate = gate;
        if opened && !self.key_opened {
            self.info(Ic::CircleCheck, t!("Доступ открыт", "You're in"), cx);
        }
        self.key_opened = false;
    }

    /// Forgets the tokens and the person (`Settings::forget_person`): the shared `Intent::SignOut`.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
        self.backend.send(Intent::SignOut, cx);
    }

    /// S32 «Выйти и сменить»: the sign-out, then «Свой сервер» over S01.
    pub fn sign_out_to_change_server(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
        self.backend.send(
            Intent::Server(crate::screens::entry::server::ServerIntent::SignOutAndChange),
            cx,
        );
    }

    /// A dialog of S32 opens (None: closes).
    pub fn set_dialog(&mut self, dialog: Option<SettingsDialog>, cx: &mut Context<Self>) {
        if self.dialog != dialog {
            self.dialog = dialog;
            cx.notify();
        }
    }

    pub fn set_consent(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.start(Busy::Consent, cx) {
            self.send(AccountIntent::SetConsent { on }, cx);
        }
    }

    pub fn consent_saved(&mut self, on: bool, cx: &mut Context<Self>) {
        self.finish(Busy::Consent);
        let was = self.me.ai_consent;
        self.me.ai_consent = on;
        if was && !on {
            self.info(
                Ic::Lock,
                t!(
                    "Согласие отозвано: фото и тексты больше не уходят",
                    "Consent withdrawn: photos and texts no longer leave the phone",
                ),
                cx,
            );
        }
        cx.emit(AccountEvent::ConsentSaved { on });
        cx.notify();
    }

    pub fn open_url(&mut self, url: &str, cx: &mut Context<Self>) {
        if !url.is_empty() {
            self.send(AccountIntent::OpenUrl { url: url.into() }, cx);
        }
    }

    // ---- the Telegram key

    /// The key as typed: a complete one asks for its preview at once; an incomplete one clears the result.
    pub fn set_code(&mut self, code: &str, cx: &mut Context<Self>) {
        if code == self.link.code {
            return;
        }
        self.link.code = code.to_string();
        if crate::components::field::key_complete(code) {
            self.link.phase = LinkPhase::Checking;
            self.send(
                AccountIntent::LinkTelegram {
                    code: code.to_string(),
                    confirm: false,
                },
                cx,
            );
        } else {
            self.link.phase = LinkPhase::Idle;
        }
        cx.notify();
    }

    /// The preview of `code` (stale answers for an older key are ignored).
    pub fn link_previewed(
        &mut self,
        code: &str,
        result: Result<LinkPreview, LinkError>,
        cx: &mut Context<Self>,
    ) {
        if code != self.link.code {
            return;
        }
        self.link.phase = match result {
            Ok(p) => LinkPhase::Ready(p),
            Err(e) => LinkPhase::Failed(e),
        };
        cx.notify();
    }

    /// «Перенести данные».
    pub fn transfer(&mut self, cx: &mut Context<Self>) {
        let LinkPhase::Ready(p) = self.link.phase.clone() else {
            return;
        };
        if !self.start(Busy::Link, cx) {
            return;
        }
        self.link.phase = LinkPhase::Moving(p);
        self.send(
            AccountIntent::LinkTelegram {
                code: self.link.code.clone(),
                confirm: true,
            },
            cx,
        );
        cx.notify();
    }

    /// The transfer answered: «Готово: 412 приёмов здесь».
    pub fn linked(&mut self, result: Result<TelegramLink, LinkError>, cx: &mut Context<Self>) {
        self.finish(Busy::Link);
        match result {
            Ok(link) => {
                let n = link.meals_moved as i64;
                self.me.telegram = Some(link);
                self.link = Link::default();
                // A key typed while waiting opens the access at once: «Готово…» is the toast of that moment.
                self.key_opened = self.gate == Gate::Pending;
                self.info(
                    Ic::CheckCheck,
                    {
                        let meals = count(n, words::MEALS);
                        tf!("Готово: {meals} здесь", "Done: {meals} moved over")
                    },
                    cx,
                );
                cx.emit(AccountEvent::Linked);
            }
            Err(e) => {
                self.link.phase = LinkPhase::Failed(e);
                cx.emit(AccountEvent::Failed(Busy::Link));
            }
        }
        cx.notify();
    }

    // ---- photos, Health, notifications

    pub fn request_photos(&mut self, cx: &mut Context<Self>) {
        if self.start(Busy::Photos, cx) {
            self.send(AccountIntent::RequestPhotos, cx);
        }
    }

    /// `photos.request` answered: full or limited access switches auto-import on from today.
    pub fn photos_answered(&mut self, access: PhotoAccess, visible: u32, cx: &mut Context<Self>) {
        self.finish(Busy::Photos);
        self.device.photos = access;
        self.device.photos_visible = visible;
        self.settings.auto_import =
            matches!(access, PhotoAccess::Authorized | PhotoAccess::Limited);
        cx.emit(AccountEvent::PhotosAnswered(access));
        cx.notify();
    }

    pub fn manage_limited(&mut self, cx: &mut Context<Self>) {
        self.send(AccountIntent::ManageLimitedPhotos, cx);
    }

    pub fn open_system_settings(&mut self, cx: &mut Context<Self>) {
        self.send(AccountIntent::OpenSystemSettings, cx);
    }

    pub fn set_auto_import(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.auto_import = on;
        self.send(AccountIntent::SetAutoImport { on }, cx);
        cx.notify();
    }

    /// Settings «Удалять фото записанных приёмов из галереи».
    pub fn set_gallery_cleanup(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.gallery_cleanup = on;
        self.send(AccountIntent::SetGalleryCleanup { on }, cx);
        cx.notify();
    }

    /// The core's counter changed (a batch ran) or its switch (another screen, a sign-out).
    pub fn gallery_cleanup_changed(&mut self, on: bool, deleted: u64, cx: &mut Context<Self>) {
        if (self.settings.gallery_cleanup, self.settings.gallery_deleted) != (on, deleted) {
            self.settings.gallery_cleanup = on;
            self.settings.gallery_deleted = deleted;
            cx.notify();
        }
    }

    /// S08 «Подключить Здоровье» (or «Установить Health Connect» on an Android without it).
    pub fn request_health(&mut self, cx: &mut Context<Self>) {
        if self.device.health == HealthAvail::NeedsInstall {
            self.send(AccountIntent::InstallHealthConnect, cx);
            return;
        }
        if self.start(Busy::Health, cx) {
            self.send(
                AccountIntent::RequestHealth {
                    settings: HealthSettings::all(),
                },
                cx,
            );
        }
    }

    /// What the person granted in the system dialog.
    pub fn health_answered(&mut self, granted: HealthSettings, cx: &mut Context<Self>) {
        self.finish(Busy::Health);
        self.settings.health = granted;
        cx.emit(AccountEvent::HealthAnswered);
        cx.notify();
    }

    /// Settings → Здоровье: one switch.
    pub fn set_health(
        &mut self,
        health: HealthSettings,
        weight_from_health: bool,
        cx: &mut Context<Self>,
    ) {
        self.settings.health = health.clone();
        self.profile.weight_from_health = weight_from_health;
        self.wizard.draft.weight_from_health = weight_from_health;
        self.send(
            AccountIntent::SetHealth {
                settings: health,
                weight_from_health,
            },
            cx,
        );
        cx.notify();
    }

    /// S09 «Разрешить уведомления»: the toggles the person picked go with the request.
    pub fn request_notifications(&mut self, cx: &mut Context<Self>) {
        if self.start(Busy::Notifications, cx) {
            self.send(
                AccountIntent::RequestNotifications {
                    reminders: self.settings.reminders.clone(),
                },
                cx,
            );
        }
    }

    pub fn notifications_answered(&mut self, access: NotifyAccess, cx: &mut Context<Self>) {
        self.finish(Busy::Notifications);
        self.device.notify = access;
        if access == NotifyAccess::Denied {
            self.settings.reminders.enabled = false;
        }
        cx.emit(AccountEvent::NotificationsAnswered);
        cx.notify();
    }

    /// S09 «Без уведомлений».
    pub fn notifications_off(&mut self, cx: &mut Context<Self>) {
        self.edit_reminders(|r| r.enabled = false, cx);
    }

    /// Any change of the reminders: kept, then re-planned by the core.
    pub fn set_reminders(&mut self, reminders: ReminderSettings, cx: &mut Context<Self>) {
        if reminders == self.settings.reminders {
            return;
        }
        self.settings.reminders = reminders.clone();
        self.send(AccountIntent::SaveReminders { reminders }, cx);
        cx.notify();
    }

    /// Edits the reminders in place and saves them.
    pub fn edit_reminders(
        &mut self,
        f: impl FnOnce(&mut ReminderSettings),
        cx: &mut Context<Self>,
    ) {
        let mut r = self.settings.reminders.clone();
        f(&mut r);
        self.set_reminders(r, cx);
    }

    // ---- the targets wizard

    /// The wizard opens: from Settings it starts from the saved profile; a running onboarding keeps its draft.
    pub fn open_wizard(&mut self, cx: &mut Context<Self>) {
        if !self.onboarding.active {
            self.wizard = Wizard {
                draft: self.profile.clone(),
                ..Wizard::default()
            };
            cx.notify();
        }
    }

    /// Edits the draft: the preview of the old draft is dropped, the errors of the edited fields cleared.
    pub fn edit_draft(&mut self, f: impl FnOnce(&mut Profile), cx: &mut Context<Self>) {
        let before = self.wizard.draft.clone();
        f(&mut self.wizard.draft);
        if self.wizard.draft == before {
            return;
        }
        let d = &self.wizard.draft;
        let e = &mut self.wizard.errors;
        if d.sex != before.sex {
            e.sex = None;
        }
        if d.age != before.age {
            e.age = None;
        }
        if d.height_cm != before.height_cm {
            e.height = None;
        }
        if d.weight_kg != before.weight_kg {
            e.weight = None;
        }
        if d.goal != before.goal {
            self.wizard.goal_error = None;
        }
        self.wizard.preview = None;
        cx.notify();
    }

    /// S10 «Дальше»: true when the step is valid; otherwise the messages show under the fields.
    pub fn check_about(&mut self, cx: &mut Context<Self>) -> bool {
        self.wizard.errors = validate_about(&self.wizard.draft);
        cx.notify();
        !self.wizard.errors.any()
    }

    /// S11 «Посчитать»: the numbers are there at once (local formulas); `PreviewTargets` confirms them.
    pub fn preview_targets(&mut self, cx: &mut Context<Self>) -> bool {
        if self.wizard.draft.goal.is_none() {
            self.wizard.goal_error = Some(err_goal());
            cx.notify();
            return false;
        }
        if derive(&self.wizard.draft).is_none() {
            self.wizard.errors = validate_about(&self.wizard.draft);
            cx.notify();
            return false;
        }
        self.send(
            AccountIntent::PreviewTargets {
                profile: self.wizard.draft.clone(),
            },
            cx,
        );
        true
    }

    /// `PreviewTargets` answered for `profile` (an answer for an older draft is dropped).
    pub fn targets_previewed(&mut self, profile: &Profile, d: Derived, cx: &mut Context<Self>) {
        if *profile == self.wizard.draft {
            self.wizard.preview = Some(d);
            cx.emit(AccountEvent::TargetsPreviewed);
            cx.notify();
        }
    }

    /// S12 «Сохранить и начать» / «Сохранить».
    pub fn save_profile(&mut self, cx: &mut Context<Self>) {
        if derive(&self.wizard.draft).is_none() {
            return;
        }
        if self.start(Busy::Profile, cx) {
            self.send(
                AccountIntent::SaveProfile {
                    profile: self.wizard.draft.clone(),
                    manual: None,
                },
                cx,
            );
        }
    }

    /// «Задать вручную»: the profile is saved, then the person's own numbers replace the computed ones.
    pub fn save_manual(&mut self, t: ManualTargets, cx: &mut Context<Self>) {
        if t.kcal <= 0 || !self.start(Busy::Profile, cx) {
            return;
        }
        self.send(
            AccountIntent::SaveProfile {
                profile: self.wizard.draft.clone(),
                manual: Some(t),
            },
            cx,
        );
    }

    /// The profile (and the manual targets, when given) are saved.
    pub fn profile_saved(&mut self, manual: Option<ManualTargets>, cx: &mut Context<Self>) {
        self.finish(Busy::Profile);
        let computed = self.wizard.derived().map(Targets::from);
        if computed.is_some() {
            self.profile = self.wizard.draft.clone();
        }
        self.targets = match (manual, computed) {
            (Some(m), base) => Some(Targets {
                kcal: m.kcal,
                protein_g: m.protein_g,
                fat_g: m.fat_g,
                carbs_g: m.carbs_g,
                fiber_g: base
                    .map(|b| b.fiber_g)
                    .unwrap_or_else(|| fiber_goal(m.kcal)),
                water_ml: base.map(|b| b.water_ml).unwrap_or(2000),
                manual: true,
            }),
            (None, Some(t)) => Some(t),
            (None, None) => self.targets,
        };
        self.me.targets_set = true;
        let kcal = self.targets.map(|t| t.kcal).unwrap_or_default();
        self.info(
            Ic::Target,
            {
                let kcal = fmt::kcal(kcal as f64);
                tf!("Норма — {kcal} в день", "Target: {kcal} a day")
            },
            cx,
        );
        cx.emit(AccountEvent::ProfileSaved);
        cx.notify();
    }

    /// S12 «Часовой пояс»: one of the list, or None to follow the phone (`phone_zone` is where it is now).
    pub fn set_timezone(&mut self, iana: Option<&str>, phone_zone: &str, cx: &mut Context<Self>) {
        self.me.zone = match iana {
            Some(z) => Zone {
                iana: z.to_string(),
                follows_phone: false,
            },
            None => Zone {
                iana: phone_zone.to_string(),
                follows_phone: true,
            },
        };
        self.send(
            AccountIntent::SetTimezone {
                iana: iana.map(str::to_string),
            },
            cx,
        );
        cx.notify();
    }

    // ---- settings

    pub fn set_auto_confirm(&mut self, hours: u32, cx: &mut Context<Self>) {
        self.me.auto_confirm_hours = hours;
        self.send(AccountIntent::SetAutoConfirm { hours }, cx);
        cx.notify();
    }

    /// Settings → Тема: applied at once and remembered.
    pub fn set_theme(&mut self, theme: ThemeChoice, cx: &mut Context<Self>) {
        self.settings.theme = theme;
        crate::design::set_theme(theme, cx);
        self.send(AccountIntent::SaveTheme { theme }, cx);
        cx.notify();
    }

    /// Settings → «Язык / Language»: applied at once (every window re-renders) and remembered.
    pub fn set_language(&mut self, choice: hz_core::i18n::LanguageChoice, cx: &mut Context<Self>) {
        self.settings.language = choice;
        crate::i18n::set_language(choice, cx);
        self.send(AccountIntent::SaveLanguage { choice }, cx);
        cx.notify();
    }

    pub fn delete_account(&mut self, cx: &mut Context<Self>) {
        if self.start(Busy::Delete, cx) {
            self.send(AccountIntent::DeleteAccount, cx);
        }
    }

    /// The account is gone: «Аккаунт удалён» (the session goes to the login).
    pub fn account_deleted(&mut self, cx: &mut Context<Self>) {
        self.finish(Busy::Delete);
        self.me.telegram = None;
        self.info(Ic::Trash, t!("Аккаунт удалён", "Account deleted"), cx);
        cx.notify();
    }

    // ---- administrators

    /// The people as the screen shows them: with the access changes still in their undo window.
    pub fn users(&self) -> Vec<User> {
        let Some(a) = &self.admin else {
            return vec![];
        };
        a.users
            .iter()
            .map(|u| {
                let mut u = u.clone();
                let held = self.held.iter().rev().find_map(|h| match h.change {
                    HeldChange::Access { user_id, access } if user_id == u.id => Some(access),
                    _ => None,
                });
                if let Some(access) = held {
                    u.access = access;
                }
                u
            })
            .collect()
    }

    /// The admin data with held changes applied (the counters follow at once).
    pub fn admin_view(&self) -> Option<Admin> {
        self.admin.as_ref().map(|a| Admin {
            users: self.users(),
            ..a.clone()
        })
    }

    pub fn load_admin(&mut self, cx: &mut Context<Self>) {
        if self.me.is_admin {
            self.send(AccountIntent::LoadAdmin, cx);
        }
    }

    /// `ListUsers` + `GetSystemStatus` answered.
    pub fn set_admin(&mut self, users: Vec<User>, system: SystemStatus, cx: &mut Context<Self>) {
        match self.admin.as_mut() {
            Some(a) => {
                a.users = users;
                a.system = system;
            }
            None => {
                self.admin = Some(Admin {
                    users,
                    system,
                    draft: String::new(),
                    telegram: true,
                })
            }
        }
        cx.notify();
    }

    /// ✓ / ✕ on a request, or the access sheet: applied on screen at once, sent when the undo window of its toast
    /// ends ([`HeldAccess`]).
    pub fn set_access(&mut self, user_id: i64, access: Access, cx: &mut Context<Self>) {
        let Some(name) = self
            .admin
            .as_ref()
            .and_then(|a| a.users.iter().find(|u| u.id == user_id))
            .map(|u| u.name.clone())
        else {
            return;
        };
        let text = match access {
            Access::Approved => tf!("{name}: доступ открыт", "{name}: access granted"),
            Access::Blocked => tf!("{name}: доступ закрыт", "{name}: access blocked"),
            Access::Pending => tf!("{name}: заявка снова ждёт", "{name}: request pending again"),
        };
        let ic = if access == Access::Approved {
            Ic::Check
        } else {
            Ic::Lock
        };
        self.hold(HeldChange::Access { user_id, access }, ic, text, cx);
    }

    /// Holds `change` for its undo window behind a toast with «Отменить».
    fn hold(&mut self, change: HeldChange, ic: Ic, text: String, cx: &mut Context<Self>) {
        let key = self.next_key;
        self.next_key += 1;
        let toast = self.toasts.update(cx, |t, _| t.reserve());
        let watch = cx.observe(&self.toasts, move |s, _, cx| s.toast_moved(key, cx));
        self.held.push(Held {
            key,
            change,
            toast,
            timer: None,
            _watch: watch,
        });
        cx.notify();
        let this = cx.entity().downgrade();
        let act = ToastAction {
            label: t!("Отменить", "Undo").into(),
            run: Rc::new(move |_, cx| {
                let _ = this.update(cx, |s: &mut AccountStore, cx| s.undo_held(key, cx));
            }),
        };
        // Shown at once, or queued behind an undo toast already on screen: the watch starts the window either way.
        self.toasts.update(cx, |t, cx| {
            t.show_as(toast, ic, text, Some(act), Some(UNDO_ONE), true, cx)
        });
    }

    /// The toasts changed: the held change `key` starts its window when its toast comes on screen, and goes out
    /// when the toast has left it.
    fn toast_moved(&mut self, key: u64, cx: &mut Context<Self>) {
        let current = self.toasts.read(cx).current().map(|t| t.id);
        let Some(h) = self.held.iter_mut().find(|h| h.key == key) else {
            return;
        };
        if current == Some(h.toast) {
            if h.timer.is_none() {
                h.timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(UNDO_ONE).await;
                    let _ = this.update(cx, |s, cx| s.commit_held(key, cx));
                }));
            }
        } else if h.timer.is_some() {
            self.commit_held(key, cx);
        }
    }

    /// «Отменить»: the change is dropped with its toast, nothing was sent (a revoked invite is back in its place).
    fn undo_held(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.held.iter().position(|h| h.key == key) else {
            return;
        };
        let h = self.held.remove(i);
        self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
        if let HeldChange::Revoke { invite, at } = h.change
            && let Some(list) = self.invites.as_mut()
            && !list.iter().any(|x| x.id == invite.id)
        {
            list.insert(at.min(list.len()), invite);
        }
        cx.notify();
    }

    fn commit_held(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.held.iter().position(|h| h.key == key) else {
            return;
        };
        let h = self.held.remove(i);
        // Called from the window's own timer too: let that task end instead of cancelling it from inside.
        if let Some(t) = h.timer {
            t.detach();
        }
        // The undo is gone with the window: its toast must not stay on screen offering it.
        let toast = h.toast;
        self.toasts.update(cx, |t, cx| t.dismiss(toast, cx));
        match h.change {
            HeldChange::Access { user_id, access } => {
                if let Some(u) = self
                    .admin
                    .as_mut()
                    .and_then(|a| a.users.iter_mut().find(|u| u.id == user_id))
                {
                    u.access = access;
                }
                self.send(AccountIntent::SetAccess { user_id, access }, cx);
            }
            HeldChange::Revoke { invite, .. } => {
                self.send(AccountIntent::RevokeInvite { id: invite.id }, cx);
            }
        }
        cx.notify();
    }

    /// Sends the changes held for undo now (accesses, revoked invites), oldest first, and takes their toasts away
    /// (the app goes to the background, the person leaves the screen).
    pub fn flush_held(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<u64> = self.held.iter().map(|h| h.key).collect();
        for k in keys {
            self.commit_held(k, cx);
        }
    }

    pub fn set_announcement(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(a) = self.admin.as_mut()
            && a.draft != text
        {
            a.draft = text.to_string();
            cx.notify();
        }
    }

    pub fn set_announcement_telegram(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(a) = self.admin.as_mut() {
            a.telegram = on;
            cx.notify();
        }
    }

    /// «Отправить 14 людям».
    pub fn publish(&mut self, cx: &mut Context<Self>) {
        let Some(a) = &self.admin else {
            return;
        };
        let text = a.draft.trim().to_string();
        let telegram = a.telegram;
        if text.is_empty() || !self.start(Busy::Publish, cx) {
            return;
        }
        self.send(AccountIntent::Publish { text, telegram }, cx);
    }

    // ---- invites (a server in local mode)

    /// S35 opened on a server in local mode: the open invites.
    pub fn load_invites(&mut self, cx: &mut Context<Self>) {
        if self.me.is_admin {
            self.send(AccountIntent::LoadInvites, cx);
        }
    }

    /// `ListInvites` answered (an invite whose revocation is still in its undo window stays off the list).
    pub fn set_invites(&mut self, mut invites: Vec<Invite>, cx: &mut Context<Self>) {
        invites.retain(|i| {
            !self.held.iter().any(
                |h| matches!(&h.change, HeldChange::Revoke { invite, .. } if invite.id == i.id),
            )
        });
        self.invites = Some(invites);
        cx.notify();
    }

    /// «Пригласить» (`InviteFor::New`) or «Новый вход для себя» (`InviteFor::Me`) opens: the form for it, nothing
    /// created yet.
    pub fn open_invite(&mut self, whom: InviteFor, cx: &mut Context<Self>) {
        self.invite_form = InviteForm {
            whom,
            ..InviteForm::default()
        };
        self.created = None;
        self.finish(Busy::Invite);
        cx.notify();
    }

    pub fn edit_invite(&mut self, f: impl FnOnce(&mut InviteForm), cx: &mut Context<Self>) {
        let before = self.invite_form.clone();
        f(&mut self.invite_form);
        if self.invite_form != before {
            cx.notify();
        }
    }

    /// «Создать». A new login into the administrator's own account is named after them (the list of invites says
    /// whose it is) and makes nobody an administrator: their rights stay as they are.
    pub fn create_invite(&mut self, cx: &mut Context<Self>) {
        if self.created.is_some() || !self.start(Busy::Invite, cx) {
            return;
        }
        let f = self.invite_form.clone();
        let (name, admin) = match &f.whom {
            InviteFor::New => (f.name.trim().to_string(), f.admin),
            InviteFor::Me => (
                self.session
                    .upgrade()
                    .map(|s| s.read(cx).name.trim().to_string())
                    .unwrap_or_default(),
                false,
            ),
        };
        self.send(
            AccountIntent::CreateInvite {
                name,
                admin,
                whom: f.whom,
            },
            cx,
        );
    }

    /// `CreateInvite` answered: the code on the sheet, the invite in the list.
    pub fn invite_created(
        &mut self,
        result: Result<CreatedInvite, String>,
        cx: &mut Context<Self>,
    ) {
        self.finish(Busy::Invite);
        match result {
            Ok(c) => {
                let list = self.invites.get_or_insert_with(Vec::new);
                list.retain(|i| i.id != c.invite.id);
                list.insert(0, c.invite.clone());
                self.created = Some(c);
                cx.emit(AccountEvent::InviteCreated);
            }
            Err(m) => {
                self.error(m, cx);
                cx.emit(AccountEvent::Failed(Busy::Invite));
            }
        }
        cx.notify();
    }

    /// «Отозвать»: gone from the list at once, with the undo toast of access changes; `RevokeInvite` goes out
    /// when its window ends (a code already given then opens nothing).
    pub fn revoke_invite(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(list) = self.invites.as_mut() else {
            return;
        };
        let Some(at) = list.iter().position(|x| x.id == id) else {
            return;
        };
        let invite = list.remove(at);
        let title = invite.title();
        let text = tf!("Приглашение «{title}» отозвано", "Invite “{title}” revoked");
        self.hold(HeldChange::Revoke { invite, at }, Ic::Ban, text, cx);
    }

    /// The revocation did not go through: the list is read again, the error said.
    pub fn revoke_failed(&mut self, message: &str, cx: &mut Context<Self>) {
        self.error(message.to_string(), cx);
        self.send(AccountIntent::LoadInvites, cx);
    }

    /// «Поделиться ссылкой» of the invite just made.
    pub fn share_invite(&mut self, server: &str, cx: &mut Context<Self>) {
        if let Some(c) = &self.created {
            let text = c.share_text(server, self.today);
            self.send(AccountIntent::ShareInvite { text }, cx);
        }
    }

    /// The sheet closes: the code is not shown again.
    pub fn close_invite(&mut self, cx: &mut Context<Self>) {
        self.created = None;
        self.invite_form = InviteForm::default();
        cx.notify();
    }

    /// «Отправил: 14 в приложении, 8 в Telegram» («… 1 не дошло»).
    pub fn published(
        &mut self,
        app: u32,
        telegram_sent: u32,
        telegram_failed: u32,
        cx: &mut Context<Self>,
    ) {
        self.finish(Busy::Publish);
        let app = fmt::int(app as i64);
        let mut text = tf!("Отправил: {app} в приложении", "Sent: {app} in the app");
        if telegram_sent > 0 || telegram_failed > 0 {
            let sent = fmt::int(telegram_sent as i64);
            text.push_str(&tf!(", {sent} в Telegram", ", {sent} in Telegram"));
        }
        if telegram_failed > 0 {
            let failed = fmt::int(telegram_failed as i64);
            text.push_str(&tf!(", {failed} не дошло", ", {failed} failed"));
        }
        if let Some(a) = self.admin.as_mut() {
            a.draft.clear();
        }
        self.info(Ic::Send, text, cx);
        cx.emit(AccountEvent::Published);
        cx.notify();
    }
}
