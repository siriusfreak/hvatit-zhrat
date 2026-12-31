//! The session and the account (DESIGN.md §2, S01–S12, S32–S36): `SessionView`s move the route guard; the
//! account store gets `Me`, the profile, the device and its settings; the account screens' intents are answered
//! by the server, the platform and the core's settings.
//!
//! The guard: no login → S01; pending → S02; blocked → S02b; no AI consent while its onboarding step is not
//! behind → S03; then the tabs, with the next onboarding step pushed over them (S04 → S05/S07 → S08 → S09 →
//! S10), each step remembered on the device once done or skipped.

use std::collections::HashSet;

use gpui::Context;
use hz_core::{
    auth::{SessionState, SessionView},
    pb,
    platform::{ErrorCode, HealthGrant, NotifyAccess, PhotoAccess},
    storage::{CachedMe, HealthSettings, HealthSyncState, Theme},
};

use super::{LiveApp, map, persist::blocking, rpc, state::UiState};
use crate::{
    design::ThemeChoice,
    icons::Ic,
    screens::settings::account::{
        AccountData, AccountIntent, Busy, Device, Flavor, HealthAvail, LinkError, ManualTargets,
        Onboarding, Os, Profile, Settings, Step, Summary, TelegramLink,
    },
    shell::routes::Tab,
    stores::Gate,
};

/// Runs of one foreground Health sync while the whole diary is still being written (each reads up to 4000 changes).
const HEALTH_CATCH_UP_RUNS: usize = 50;

/// Whose device state it is: the login (`sub`), or the user id on a server without login.
fn owner_of(me: &pb::Me) -> String {
    if me.sub.is_empty() {
        format!("user:{}", me.user_id)
    } else {
        me.sub.clone()
    }
}

/// The guard's place for a signed-in account.
pub(crate) fn gate_for(me: &pb::Me, ui: &UiState) -> Gate {
    if !me.ai_consent && !ui.done().contains(&Step::Consent) && !ui.onboarding_finished {
        Gate::Consent
    } else {
        Gate::Ready
    }
}

fn theme_of(t: Theme) -> ThemeChoice {
    match t {
        Theme::System => ThemeChoice::System,
        Theme::Light => ThemeChoice::Light,
        Theme::Dark => ThemeChoice::Dark,
    }
}

fn theme_to(t: ThemeChoice) -> Theme {
    match t {
        ThemeChoice::System => Theme::System,
        ThemeChoice::Light => Theme::Light,
        ThemeChoice::Dark => Theme::Dark,
    }
}

/// What the OS granted, as the Settings toggles read it.
fn granted(asked: &HealthSettings, g: &HealthGrant) -> HealthSettings {
    let w = |s: &str| g.granted_write.iter().any(|x| x == s);
    let r = |s: &str| g.granted_read.iter().any(|x| x == s);
    HealthSettings {
        write_meals: asked.write_meals && w("nutrition"),
        write_water: asked.write_water && w("water"),
        read_weight: asked.read_weight && r("weight"),
        read_workouts: asked.read_workouts && r("workouts"),
        read_activity: asked.read_activity && (r("steps") || r("active_energy")),
    }
}

impl LiveApp {
    /// The account the last session left on the device, shown at once (DESIGN.md §15: the first frame is the
    /// app from its cache, not a spinner); the restore confirms it or moves the guard.
    pub(super) fn optimistic_start(&mut self, core: &hz_core::Core, cx: &mut Context<Self>) {
        let Some(me) = core.store.load::<CachedMe>().me() else {
            return;
        };
        if pb::Access::try_from(me.access) != Ok(pb::Access::Approved) || me.user_id == 0 {
            return;
        }
        self.adopt(&me, cx);
        let gate = gate_for(&me, &self.ui);
        self.move_gate(gate, cx);
        if let Some(day) = core.cached_day() {
            self.day_raw = Some(day.clone());
            self.show_day(day, cx);
        }
        if let Some(list) = core.cached_drafts() {
            self.replace_drafts(list.drafts, list.open_count, None);
            self.publish(cx);
        }
    }

    /// A new view of the session: the guard, the login button's state, the account.
    pub(super) fn on_session(&mut self, view: SessionView, cx: &mut Context<Self>) {
        self.show_server(&view, cx);
        let was_signing_in = self.stores.session.read(cx).busy;
        let gate = match &view.state {
            // Not restored yet: the optimistic start (or the splash) stays.
            SessionState::Unknown => return,
            SessionState::SignedOut | SessionState::SigningIn => Gate::SignedOut,
            SessionState::Pending { .. } => Gate::Pending,
            SessionState::Blocked { .. } => Gate::Blocked,
            SessionState::SignedIn { me } => {
                self.adopt(me, cx);
                gate_for(me, &self.ui)
            }
        };
        if let Some(me) = view.state.me()
            && !view.state.is_signed_in()
        {
            self.adopt(me, cx);
        }
        let signing_in = view.state == SessionState::SigningIn;
        let error = view.error.clone();
        let offline = view.offline;
        self.stores.session.update(cx, |s, cx| {
            if signing_in {
                s.busy = true;
                s.error = None;
            } else {
                s.busy = false;
                // S01's banner: why the login failed (offline, the browser could not open…).
                s.error = if gate == Gate::SignedOut {
                    error.clone()
                } else {
                    None
                };
            }
            cx.notify();
        });
        if was_signing_in && !signing_in && gate == Gate::SignedOut && error.is_none() {
            self.info(Ic::X, t!("Вход отменён", "Sign-in cancelled"), cx);
        }
        if view.update_required {
            self.error(
                t!(
                    "Эта версия приложения устарела: сервер её больше не обслуживает. Обнови приложение.",
                    "This version of the app is outdated: the server no longer supports it. Please update the app."
                ),
                cx,
            );
        }
        if offline && self.signed_in() {
            let at = self.clock_now();
            self.inbox.offline_since.get_or_insert(at);
            self.publish(cx);
        }
        self.move_gate(gate, cx);
    }

    /// The account of `me` into the stores: everything when it is another person (or the first time), the
    /// fields of `Me` otherwise.
    pub(super) fn adopt(&mut self, me: &pb::Me, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        // The same login on another diary (LinkTelegram moved it onto the Telegram user): the stream is bound to
        // the user it opened for, the workouts known are the other diary's.
        let moved = self
            .me
            .as_ref()
            .is_some_and(|m| m.user_id != 0 && me.user_id != 0 && m.user_id != me.user_id);
        if moved && self.signed_in() {
            log::info!("live: the account moved to another diary: the drafts stream starts again");
            self.known_credits = None;
            self.start_watch(cx);
        }
        let owner = owner_of(me);
        if self.ui.owner != owner {
            let saved = core.store.load::<UiState>();
            self.ui = if saved.owner == owner {
                saved
            } else {
                UiState::fresh(&owner)
            };
            // The consent given on the server is that step behind.
            if me.ai_consent {
                self.ui.mark(Step::Consent);
            }
            let ui = self.ui.clone();
            self.save_ui(|u| *u = ui);
        } else if me.ai_consent && !self.ui.done().contains(&Step::Consent) {
            self.save_ui(|u| u.mark(Step::Consent));
        }
        let phone_zone = core.info.timezone.clone();
        let chosen = core.settings().timezone;
        let mapped = map::me(me, &phone_zone, chosen.as_deref(), self.ui.telegram_moved);
        let name = {
            let n = map::clean(&me.display_name);
            if n.is_empty() { me.username.clone() } else { n }
        };
        let account_line = if !me.email.is_empty() {
            me.email.clone()
        } else if !me.username.is_empty() {
            me.username.clone()
        } else {
            String::new()
        };
        self.stores.session.update(cx, |s, cx| {
            s.name = name.clone();
            s.account = account_line;
            cx.notify();
        });
        if self.loaded_owner.as_deref() != Some(owner.as_str()) {
            self.loaded_owner = Some(owner);
            let settings = core.settings();
            let data = AccountData {
                me: mapped,
                profile: Profile::default(),
                targets: None,
                settings: Settings {
                    auto_import: settings.auto_import.enabled,
                    // The core's own truth: the switch and the gallery search both on.
                    gallery_cleanup: hz_core::photos::cleanup::active(&settings),
                    gallery_deleted: core.photos.cleanup_view().deleted_total,
                    reminders: settings.reminders.clone(),
                    health: settings.health.clone(),
                    theme: theme_of(settings.theme),
                    language: settings.language,
                },
                device: self.device_base(&core),
                onboarding: Onboarding {
                    active: !self.ui.onboarding_finished,
                    done: self.ui.done(),
                },
                // Counted when S32 or S34 opens: no number before that.
                summary: None,
                admin: None,
                today: self.today,
            };
            self.stores.account.update(cx, |a, cx| a.load(data, cx));
            let letter: String = name
                .chars()
                .next()
                .map(|c| c.to_uppercase().collect())
                .unwrap_or_default();
            self.stores.today.update(cx, |t, cx| {
                t.day.letter = letter;
                cx.notify();
            });
            self.load_device(cx);
            self.read_health_written(cx);
            // The containers of this account: the cached list at once, the server's after it (ADR-0005).
            self.load_containers(cx);
        } else {
            self.stores.account.update(cx, |a, cx| {
                a.me = mapped;
                cx.notify();
            });
        }
        self.me = Some(me.clone());
    }

    /// What `app.info` says of this device (the statuses follow from [`LiveApp::load_device`]).
    fn device_base(&self, core: &hz_core::Core) -> Device {
        let info = &core.info;
        Device {
            os: match info.platform.as_str() {
                "ios" => Os::Ios,
                "android" => Os::Android,
                _ => Os::Desktop,
            },
            flavor: if info.flavor == "play" {
                Flavor::Play
            } else {
                Flavor::Auto
            },
            photos: PhotoAccess::NotDetermined,
            photos_visible: 0,
            photos_delete: false,
            notify: NotifyAccess::NotDetermined,
            health: HealthAvail::Unavailable,
            phone_zone: info.timezone.clone(),
            app_label: format!(
                "{} {} ({})",
                crate::i18n::app_name(),
                info.app_version,
                info.build
            ),
            // The server's own page (https only); the build's own server has it at /privacy even before it says so.
            privacy_url: super::server::privacy_of(&core.session.view(), core.on_default_server()),
            telegram: super::server::telegram_of(&core.session.view()),
        }
    }

    /// The photo, notification and Health statuses of the device.
    pub(super) fn load_device(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |this, cx| {
            let p = core.platform.clone();
            let (photos, notify, health) = hz_core::rt::on_rt(async move {
                futures::join!(p.photos.status(), p.notifier.status(), p.health.status())
            })
            .await;
            let _ = this.update(cx, |a, cx| {
                a.stores.account.update(cx, |s, cx| {
                    if let Ok(st) = photos {
                        s.device.photos = st.status;
                        s.device.photos_delete = st.delete_supported;
                        if !st.auto_supported && s.device.os == Os::Android {
                            s.device.flavor = Flavor::Play;
                        }
                    }
                    if let Ok(n) = notify {
                        s.device.notify = n;
                    }
                    s.device.health = match health {
                        Ok(h) if h.available => HealthAvail::Available,
                        Ok(h) if h.needs_install => HealthAvail::NeedsInstall,
                        _ => HealthAvail::Unavailable,
                    };
                    cx.notify();
                });
                a.publish(cx);
            });
        })
        .detach();
    }

    /// Sets the guard and does what entering or leaving a place means.
    pub(super) fn move_gate(&mut self, gate: Gate, cx: &mut Context<Self>) {
        let prev = self.gate;
        if gate == prev {
            return;
        }
        self.gate = gate;
        self.stores.session.update(cx, |s, cx| s.set_gate(gate, cx));
        let was_in = matches!(prev, Gate::Ready | Gate::Consent);
        let is_in = matches!(gate, Gate::Ready | Gate::Consent);
        if is_in && !was_in {
            self.signed_in_started(cx);
        }
        if !is_in && was_in {
            self.signed_in_ended(cx);
        }
        if gate == Gate::Ready && prev != Gate::Consent {
            // A cold start, a sign-in or an approval: the next onboarding step goes over the tabs. (From S03 the
            // consent screen pushes it itself.)
            self.push_onboarding(cx);
        }
        if let Some(link) = self.pending_link.take() {
            self.open_link(link, cx);
        }
    }

    fn push_onboarding(&mut self, cx: &mut Context<Self>) {
        let (next, device, active) = {
            let a = self.stores.account.read(cx);
            (a.next_step(), a.device.clone(), a.onboarding.active)
        };
        if !active {
            // Done before (or never needed): the tour, once per device and version.
            self.maybe_tour(cx);
            return;
        }
        match next {
            Some(step) => {
                let route = step.route(&device);
                let on_top = self.nav.read(cx).stack().last() == Some(&route);
                if !on_top {
                    self.nav.update(cx, |n, cx| n.push(route, cx));
                }
            }
            None => {
                self.save_ui(|u| u.onboarding_finished = true);
                self.stores.account.update(cx, |a, cx| {
                    a.onboarding.active = false;
                    cx.notify();
                });
                self.maybe_tour(cx);
            }
        }
    }

    /// The person is in: the drafts stream, the day, the profile, the loop, the queue's cards.
    fn signed_in_started(&mut self, cx: &mut Context<Self>) {
        self.start_watch(cx);
        // Reports asked before (the splash, the last person) were dropped: the screen asks again.
        self.stores.charts.update(cx, |c, cx| c.clear(cx));
        self.load_today(cx);
        self.load_profile(cx);
        self.refresh_local(cx);
        self.sync_now(cx);
        self.flush_feedback(cx);
    }

    /// Signed out, deleted, closed: nothing of the person stays on screen, in memory or on its way to a file.
    fn signed_in_ended(&mut self, cx: &mut Context<Self>) {
        self.forget_account();
        self.stores.containers.update(cx, |c, cx| c.forget(cx));
        self.stores.feedback.update(cx, |f, cx| f.forget(cx));
        if self.badge.take().is_some_and(|b| b > 0)
            && let Some(core) = self.core()
        {
            let n = core.platform.notifier.clone();
            cx.spawn(async move |_, _| {
                let _ = n.badge(0).await;
            })
            .detach();
        }
        let today = self.today;
        self.stores.inbox.update(cx, |s, cx| {
            s.scan = None;
            s.checked_at = None;
            s.banners.clear();
            s.set_drafts(vec![], 0, cx);
        });
        let letter = String::new();
        self.stores.today.update(cx, |t, cx| {
            t.forget_logged();
            t.set_day(map::empty_today(today, &letter), cx)
        });
        self.stores
            .meals
            .update(cx, |m, cx| m.set_meals(vec![], cx));
        self.stores
            .receipts
            .update(cx, |r, cx| r.set_receipts(vec![], cx));
        self.stores.carry.update(cx, |c, cx| c.set_offer(None, cx));
        self.stores.history.update(cx, |h, cx| {
            h.forget(today, cx);
        });
        self.stores.charts.update(cx, |c, cx| c.clear(cx));
        self.stores.bank.update(cx, |b, cx| b.reset(today, cx));
        self.stores.water.update(cx, |w, cx| {
            w.set_entries(vec![], crate::fmt::Clock::hm(0, 0), cx)
        });
        self.nav
            .update(cx, |n, cx| n.reset(Tab::Today, vec![], None, cx));
        crate::photo::Photos::retry_failed(cx);
    }

    // ------------------------------------------------ S01, S02

    pub(super) fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |this, cx| {
            let view = core.session.login().await;
            let _ = this.update(cx, |a, cx| {
                let gate = a.gate;
                a.stores.session.update(cx, |s, cx| {
                    let result = match (&view.state, &view.error) {
                        (SessionState::SignedOut, Some(e)) => Err(e.clone()),
                        _ => Ok(gate),
                    };
                    s.finish_sign_in(result, cx)
                });
            });
        })
        .detach();
    }

    pub(super) fn sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let ui = self.store();
        cx.spawn(async move |this, cx| {
            core.session.logout().await;
            if let Some(store) = ui {
                let _ = store.remove::<UiState>();
            }
            let _ = this.update(cx, |a, cx| {
                a.ui = UiState::default();
                a.loaded_owner = None;
                a.me = None;
                let today = a.today;
                a.stores
                    .account
                    .update(cx, |s, cx| s.load(AccountData::empty(today), cx));
                a.move_gate(Gate::SignedOut, cx);
            });
        })
        .detach();
    }

    /// S02 «Проверить ещё раз» and the quiet foreground check: `GetMe`.
    pub(super) fn check_access(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |this, cx| {
            let view = core.session.refresh().await;
            let approved = matches!(view.state, SessionState::SignedIn { .. });
            let _ = this.update(cx, |a, cx| {
                if let Some(e) = view.error.as_deref()
                    && a.stores.account.read(cx).is_busy(Busy::Access)
                {
                    a.stores
                        .account
                        .update(cx, |s, cx| s.failed(Busy::Access, e, cx));
                    return;
                }
                a.stores
                    .account
                    .update(cx, |s, cx| s.access_checked(approved, cx));
            });
        })
        .detach();
    }

    // ------------------------------------------------ the account screens

    pub(super) fn account_intent(&mut self, intent: AccountIntent, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        match intent {
            AccountIntent::SetConsent { on } => {
                let fut = rpc!(
                    core,
                    account.set_consent(pb::SetConsentRequest { ai_photos: on })
                );
                let session = core.session.clone();
                self.call(cx, fut, move |a, res, cx| match res {
                    Ok(r) => {
                        if let Some(me) = r.me {
                            let s = session.clone();
                            cx.spawn(async move |_, _| {
                                s.adopt_me(me).await;
                            })
                            .detach();
                        }
                        a.stores.account.update(cx, |s, cx| s.consent_saved(on, cx));
                        if on {
                            // Photos that waited for the consent go now.
                            a.sync_now(cx);
                        }
                        a.publish(cx);
                    }
                    Err(e) => a
                        .stores
                        .account
                        .update(cx, |s, cx| s.failed(Busy::Consent, &e.message, cx)),
                });
            }
            AccountIntent::StepDone { step, finished } => {
                self.save_ui(|u| {
                    u.mark(step);
                    if finished {
                        u.onboarding_finished = true;
                    }
                });
                if step == Step::Consent && self.gate == Gate::Consent {
                    self.move_gate(Gate::Ready, cx);
                }
            }
            AccountIntent::LinkTelegram { code, confirm } => self.link_telegram(code, confirm, cx),
            AccountIntent::RequestPhotos => {
                let photos = core.photos.clone();
                let platform = core.platform.clone();
                cx.spawn(async move |this, cx| {
                    let res = photos.enable().await;
                    let status = match &res {
                        Ok(st) => Some(st.status),
                        Err(_) => platform.photos.status().await.ok().map(|s| s.status),
                    };
                    let _ = this.update(cx, |a, cx| {
                        let access = status.unwrap_or(PhotoAccess::Denied);
                        a.stores
                            .account
                            .update(cx, |s, cx| s.photos_answered(access, 0, cx));
                        match res {
                            Ok(_) => a.sync_now(cx),
                            Err(e) if e.code == ErrorCode::Unavailable => {
                                a.stores.account.update(cx, |s, cx| {
                                    s.settings.auto_import = false;
                                    cx.notify();
                                });
                            }
                            Err(_) => {}
                        }
                        a.publish(cx);
                    });
                })
                .detach();
            }
            AccountIntent::ManageLimitedPhotos => {
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let _ = p.photos.manage_limited().await;
                })
                .detach();
            }
            AccountIntent::OpenSystemSettings => {
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let _ = p.system.open_settings().await;
                })
                .detach();
            }
            AccountIntent::SetAutoImport { on } => {
                let photos = core.photos.clone();
                cx.spawn(async move |this, cx| {
                    if on {
                        let res = photos.enable().await;
                        let _ = this.update(cx, |a, cx| match res {
                            Ok(st) => {
                                a.stores.account.update(cx, |s, cx| {
                                    s.device.photos = st.status;
                                    cx.notify();
                                });
                                a.sync_now(cx);
                            }
                            Err(e) => {
                                a.stores.account.update(cx, |s, cx| {
                                    s.settings.auto_import = false;
                                    cx.notify();
                                });
                                a.error(e.message, cx);
                            }
                        });
                    } else {
                        photos.disable().await;
                        let _ = this.update(cx, |a, cx| a.publish(cx));
                    }
                })
                .detach();
            }
            AccountIntent::SetGalleryCleanup { on } => {
                // After the draft notes given before (one file worker, in order).
                let photos = core.photos.clone();
                self.disk.blocking(move || photos.set_gallery_cleanup(on));
            }
            AccountIntent::RequestHealth { settings } => {
                let health = core.health.clone();
                cx.spawn(async move |this, cx| {
                    let res = health.apply_settings(settings.clone()).await;
                    let _ = this.update(cx, |a, cx| match res {
                        Ok(g) => {
                            let got = granted(&settings, &g);
                            a.stores
                                .account
                                .update(cx, |s, cx| s.health_answered(got, cx));
                            a.health_sync(cx);
                        }
                        Err(e) => {
                            a.stores
                                .account
                                .update(cx, |s, cx| s.failed(Busy::Health, &e.message, cx));
                        }
                    });
                })
                .detach();
            }
            AccountIntent::SetHealth {
                settings,
                weight_from_health,
            } => {
                let health = core.health.clone();
                let before = core.settings().health;
                cx.spawn(async move |this, cx| {
                    let res = if settings != before {
                        health.apply_settings(settings.clone()).await.map(|_| ())
                    } else {
                        Ok(())
                    };
                    let _ = this.update(cx, |a, cx| {
                        if let Err(e) = res {
                            a.error(e.message, cx);
                        } else {
                            a.health_sync(cx);
                        }
                        a.set_weight_from_health(weight_from_health, cx);
                    });
                })
                .detach();
            }
            AccountIntent::InstallHealthConnect => {
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let url =
                        "https://play.google.com/store/apps/details?id=com.google.android.apps.healthdata";
                    if p.system.open_url(url.into()).await.is_err() {
                        let _ = p.health.open().await;
                    }
                })
                .detach();
            }
            AccountIntent::RequestNotifications { reminders } => {
                self.update_settings(move |s| s.reminders = reminders);
                let notifier = core.platform.notifier.clone();
                cx.spawn(async move |this, cx| {
                    let access = notifier.request().await.unwrap_or(NotifyAccess::Denied);
                    let _ = this.update(cx, |a, cx| {
                        a.stores
                            .account
                            .update(cx, |s, cx| s.notifications_answered(access, cx));
                        if access == NotifyAccess::Denied {
                            a.update_settings(|s| s.reminders.enabled = false);
                        }
                        a.replan();
                    });
                })
                .detach();
            }
            AccountIntent::SaveReminders { reminders } => {
                self.update_settings(move |s| s.reminders = reminders);
                self.replan();
            }
            AccountIntent::PreviewTargets { profile } => {
                let req = pb::PreviewTargetsRequest {
                    profile: Some(map::profile_pb(&profile)),
                };
                let fut = rpc!(core, profile.preview_targets(req));
                self.call(cx, fut, move |a, res, cx| {
                    // Without the server the local formulas stand (the wizard already shows them).
                    if let Ok(r) = res
                        && let Some(d) = r.derived.as_ref().and_then(|d| map::derived(d, &profile))
                    {
                        a.stores
                            .account
                            .update(cx, |s, cx| s.targets_previewed(&profile, d, cx));
                    }
                });
            }
            AccountIntent::SaveProfile { profile, manual } => {
                self.save_profile(profile, manual, cx)
            }
            AccountIntent::SetTimezone { iana } => {
                // The core keeps the day in the chosen zone (or the phone's again) and the account follows it.
                let fut = async move {
                    let store = core.store.clone();
                    blocking(move || {
                        store.update::<hz_core::storage::Settings, _>(|s| s.timezone = iana)
                    })
                    .await
                    .map_err(|e| {
                        hz_core::api::ApiError::new(
                            hz_core::api::Code::Internal,
                            tf!(
                                "Часовой пояс не сохранился: {e}",
                                "The time zone wasn't saved: {e}"
                            ),
                        )
                    })?;
                    core.reload_zone().await;
                    let tz = core.zone().name();
                    let r = core
                        .api
                        .unary(
                            pb::UpdateMeRequest {
                                timezone: tz,
                                ..Default::default()
                            },
                            |c, r| async move { c.account().update_me(r).await },
                        )
                        .await?;
                    if let Some(me) = r.me {
                        core.session.adopt_me(me).await;
                    }
                    Ok(())
                };
                self.call(cx, fut, |a, res, cx| match res {
                    Ok(()) => {
                        if a.new_day_if_needed(cx) {
                            a.load_today(cx);
                        }
                        a.replan();
                        a.publish(cx);
                    }
                    Err(e) => a.error(e.message, cx),
                });
            }
            AccountIntent::SetAutoConfirm { hours } => {
                let req = pb::UpdateMeRequest {
                    auto_confirm_set: true,
                    auto_confirm_hours: hours.min(72) as i32,
                    ..Default::default()
                };
                self.update_me(req, cx);
            }
            AccountIntent::SaveTheme { theme } => {
                self.update_settings(move |s| s.theme = theme_to(theme));
            }
            AccountIntent::SaveLanguage { choice } => {
                // Stored, applied to the core's texts and told to the server (its status lines, its errors),
                // then everything on screen is asked for again in the new language.
                let core = core.clone();
                cx.spawn(async move |this, cx| {
                    let locale =
                        hz_core::rt::on_rt(async move { core.set_language(choice).await }).await;
                    let _ = this.update(cx, |a, cx| a.relocalize(locale, cx));
                })
                .detach();
            }
            AccountIntent::LoadSummary => self.load_summary(cx),
            AccountIntent::DeleteAccount => {
                let session = core.session.clone();
                let store = core.store.clone();
                cx.spawn(async move |this, cx| {
                    let res = session.delete_account().await;
                    let _ = this.update(cx, |a, cx| match res {
                        Ok(_) => {
                            let _ = store.remove::<UiState>();
                            a.ui = UiState::default();
                            a.loaded_owner = None;
                            a.me = None;
                            a.stores.account.update(cx, |s, cx| s.account_deleted(cx));
                            a.move_gate(Gate::SignedOut, cx);
                        }
                        Err(e) => a
                            .stores
                            .account
                            .update(cx, |s, cx| s.failed(Busy::Delete, &e.message, cx)),
                    });
                })
                .detach();
            }
            AccountIntent::OpenUrl { url } => {
                // Pages of the server only (its privacy policy): never another app's scheme or our own deep links.
                let url = super::server::safe_page(&url);
                if url.is_empty() {
                    return;
                }
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let _ = p.system.open_url(url).await;
                })
                .detach();
            }
            AccountIntent::LoadAdmin => self.load_admin(cx),
            AccountIntent::LoadInvites => self.load_invites(cx),
            AccountIntent::CreateInvite { name, admin, whom } => {
                self.create_invite(name, admin, whom, cx)
            }
            AccountIntent::RevokeInvite { id } => self.revoke_invite(id, cx),
            AccountIntent::ShareInvite { text } => self.share_text(text, cx),
            AccountIntent::SetAccess { user_id, access } => {
                let req = pb::SetAccessRequest {
                    user_id,
                    access: map::access_pb(access) as i32,
                };
                let fut = rpc!(core, admin.set_access(req));
                self.call(cx, fut, |a, res, cx| match res {
                    Ok(_) => a.load_admin(cx),
                    Err(e) => {
                        a.error(e.message, cx);
                        a.load_admin(cx);
                    }
                });
            }
            AccountIntent::Publish { text, telegram } => {
                let req = pb::PublishAnnouncementRequest { text, telegram };
                let fut = rpc!(core, admin.publish_announcement(req));
                self.call(cx, fut, |a, res, cx| match res {
                    Ok(r) => {
                        let app = a
                            .stores
                            .account
                            .read(cx)
                            .admin_view()
                            .map(|v| v.recipients() as u32)
                            .unwrap_or(0);
                        a.stores.account.update(cx, |s, cx| {
                            s.published(
                                app,
                                r.telegram_sent.max(0) as u32,
                                r.telegram_failed.max(0) as u32,
                                cx,
                            )
                        });
                    }
                    Err(e) => a
                        .stores
                        .account
                        .update(cx, |s, cx| s.failed(Busy::Publish, &e.message, cx)),
                });
            }
        }
    }

    /// The device settings change, off the UI thread and before anything given after it (a re-plan reads them).
    fn update_settings(&self, f: impl FnOnce(&mut hz_core::storage::Settings) + Send + 'static) {
        let Some(core) = self.core() else { return };
        self.disk.blocking(move || {
            if let Err(e) = core.update_settings(f) {
                log::warn!("live: settings not saved: {e}");
            }
        });
    }

    /// `UpdateMe`, then the session adopts the new `Me`.
    fn update_me(&mut self, req: pb::UpdateMeRequest, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let session = core.session.clone();
        let fut = rpc!(core, account.update_me(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(me) = r.me {
                    cx.spawn(async move |_, _| {
                        session.adopt_me(me).await;
                    })
                    .detach();
                }
            }
            Err(e) => a.error(e.message, cx),
        });
    }

    /// S04: the preview (always asked first: the server answers `NEEDS_CONFIRM` with it), then the transfer on
    /// «Перенести данные».
    fn link_telegram(&mut self, code: String, confirm: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let req = pb::LinkTelegramRequest {
            code: code.clone(),
            confirm,
        };
        let fut = rpc!(core, account.link_telegram(req));
        let session = core.session.clone();
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| {
            let link_error = |e: &hz_core::api::ApiError| -> LinkError {
                match e.reason {
                    pb::Reason::LinkCodeInvalid => LinkError::Invalid,
                    pb::Reason::AlreadyLinked => LinkError::AlreadyLinked,
                    pb::Reason::Limit => LinkError::TooMany,
                    _ => LinkError::Other(e.message.clone()),
                }
            };
            match (confirm, res) {
                // The first call: whose diary the key opens.
                (false, Err(e)) if e.has_reason(pb::Reason::NeedsConfirm) => {
                    let preview = e.link_preview().map(|p| map::link_preview(&p, &tz));
                    let result = preview.ok_or_else(|| LinkError::Other(e.message.clone()));
                    a.stores
                        .account
                        .update(cx, |s, cx| s.link_previewed(&code, result, cx));
                }
                (false, Ok(r)) => {
                    // An older server links at once: that is the transfer.
                    a.linked(r, session.clone(), cx);
                }
                (false, Err(e)) => {
                    let err = link_error(&e);
                    a.stores
                        .account
                        .update(cx, |s, cx| s.link_previewed(&code, Err(err), cx));
                }
                (true, Ok(r)) => a.linked(r, session.clone(), cx),
                (true, Err(e)) => {
                    let err = link_error(&e);
                    a.stores.account.update(cx, |s, cx| s.linked(Err(err), cx));
                }
            }
        });
    }

    fn linked(
        &mut self,
        r: pb::LinkTelegramResponse,
        session: hz_core::auth::Session,
        cx: &mut Context<Self>,
    ) {
        let moved = r
            .preview
            .as_ref()
            .map(|p| p.telegram_meals.max(0) as u32)
            .unwrap_or(0);
        self.save_ui(|u| u.telegram_moved = moved);
        let username =
            r.me.as_ref()
                .map(|m| m.telegram_username.trim_start_matches('@').to_string())
                .unwrap_or_default();
        self.stores.account.update(cx, |s, cx| {
            s.linked(
                Ok(TelegramLink {
                    username,
                    meals_moved: moved,
                }),
                cx,
            )
        });
        if let Some(me) = r.me {
            cx.spawn(async move |_, _| {
                session.adopt_me(me).await;
            })
            .detach();
        }
        // The bot's diary brought the profile, the targets, the meals.
        self.load_profile(cx);
        self.load_today(cx);
        self.stores.charts.update(cx, |c, cx| c.clear(cx));
        let today = self.today;
        self.stores.bank.update(cx, |b, cx| b.reset(today, cx));
    }

    /// The profile and its targets (S10–S12, S32).
    pub(super) fn load_profile(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if !self.signed_in() {
            return;
        }
        let fut = rpc!(core, profile.get_profile(pb::GetProfileRequest {}));
        self.call(cx, fut, |a, res, cx| {
            if let Ok(r) = res
                && let Some(v) = r.view
            {
                let profile = v.profile.as_ref().map(map::profile).unwrap_or_default();
                let targets = map::targets(&v);
                let idle = a.stores.account.read(cx).is_idle();
                a.stores.account.update(cx, |s, cx| {
                    let editing = s.wizard.draft != s.profile;
                    s.profile = profile.clone();
                    s.targets = targets;
                    s.me.targets_set = v.targets_set;
                    // A wizard the person is filling in keeps their draft.
                    if !editing && idle {
                        s.wizard.draft = profile;
                    }
                    cx.notify();
                });
            }
        });
    }

    /// S12 «Сохранить»: `UpdateProfile`, then the person's own numbers (a profile save replaces them).
    fn save_profile(
        &mut self,
        profile: Profile,
        manual: Option<ManualTargets>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let req = pb::UpdateProfileRequest {
            profile: Some(map::profile_pb(&profile)),
        };
        let fut = async move {
            let r = api
                .unary(
                    req,
                    |c, r| async move { c.profile().update_profile(r).await },
                )
                .await?;
            match manual {
                Some(m) => {
                    let req = pb::SetManualTargetsRequest {
                        targets: Some(pb::DailyTargets {
                            kcal: m.kcal as i32,
                            protein_g: m.protein_g as i32,
                            fat_g: m.fat_g as i32,
                            carbs_g: m.carbs_g as i32,
                        }),
                    };
                    api.unary(req, |c, r| async move {
                        c.profile().set_manual_targets(r).await
                    })
                    .await
                    .map(|r| r.view)
                }
                None => Ok(r.view),
            }
        };
        let session = core.session.clone();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(_) => {
                a.stores
                    .account
                    .update(cx, |s, cx| s.profile_saved(manual, cx));
                // `Me.targets_set` and today's targets moved.
                cx.spawn(async move |_, _| {
                    session.refresh().await;
                })
                .detach();
                a.load_today(cx);
                let today = a.today;
                a.stores.bank.update(cx, |b, cx| b.reset(today, cx));
                a.stores.charts.update(cx, |c, cx| c.clear(cx));
            }
            Err(e) => a
                .stores
                .account
                .update(cx, |s, cx| s.failed(Busy::Profile, &e.message, cx)),
        });
    }

    /// «Брать вес из Здоровья»: a field of the profile, so the profile is saved with it; manual targets are put
    /// back after it (a profile save replaces them).
    fn set_weight_from_health(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(core, profile.get_profile(pb::GetProfileRequest {}));
        self.call(cx, fut, move |a, res, cx| {
            let Ok(view) = res.map(|r| r.view.unwrap_or_default()) else {
                return;
            };
            let Some(mut p) = view.profile else { return };
            if !view.profile_set || p.weight_from_health == on {
                return;
            }
            p.weight_from_health = on;
            let manual = map::targets(&view)
                .filter(|t| t.manual)
                .map(|t| ManualTargets {
                    kcal: t.kcal,
                    protein_g: t.protein_g,
                    fat_g: t.fat_g,
                    carbs_g: t.carbs_g,
                });
            let Some(core) = a.core() else { return };
            let api = core.api.clone();
            let fut = async move {
                api.unary(
                    pb::UpdateProfileRequest { profile: Some(p) },
                    |c, r| async move { c.profile().update_profile(r).await },
                )
                .await?;
                if let Some(m) = manual {
                    let req = pb::SetManualTargetsRequest {
                        targets: Some(pb::DailyTargets {
                            kcal: m.kcal as i32,
                            protein_g: m.protein_g as i32,
                            fat_g: m.fat_g as i32,
                            carbs_g: m.carbs_g as i32,
                        }),
                    };
                    api.unary(req, |c, r| async move {
                        c.profile().set_manual_targets(r).await
                    })
                    .await?;
                }
                Ok(())
            };
            a.call(cx, fut, |a, res, cx| {
                if let Err(e) = res {
                    a.error(e.message, cx);
                }
                a.load_profile(cx);
            });
        });
    }

    /// One Health sync (after its settings changed): writes what is new, reads weights and workouts. While the whole
    /// diary is still being written (a catch-up of months, more than one run's pages) it runs again, and the
    /// «Записано в Здоровье» marks follow after each run.
    pub(super) fn health_sync(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if !self.stores.account.read(cx).settings.health.any() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for _ in 0..HEALTH_CATCH_UP_RUNS {
                let rep = core.health.run(None).await;
                log::info!(
                    "live: health sync: {} errors, stopped {:?}, catching up {} ({} written)",
                    rep.errors.len(),
                    rep.stopped,
                    rep.catching_up,
                    rep.catch_up_written
                );
                let more = rep.catching_up && rep.stopped.is_none();
                if this
                    .update(cx, |a, cx| {
                        a.read_health_written(cx);
                        if !more {
                            a.load_today(cx);
                        }
                    })
                    .is_err()
                    || !more
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Which meals this device wrote into Health (S21's «Записано в Здоровье»), read off the UI thread.
    pub(super) fn read_health_written(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |this, cx| {
            let written = blocking(move || {
                if !core.settings().health.write_meals {
                    return HashSet::new();
                }
                core.store
                    .load::<HealthSyncState>()
                    .written
                    .keys()
                    // Either form: a server other than the build's own names itself in its sync ids.
                    .filter_map(|k| hz_core::health::meal_id_of(k))
                    .collect()
            })
            .await;
            let _ = this.update(cx, |a, _| a.health_written = written);
        })
        .detach();
    }

    /// S35: the people and the server.
    fn load_admin(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let me = self
            .me
            .as_ref()
            .map(|m| (m.user_id, m.is_admin))
            .unwrap_or((0, false));
        let api = core.api.clone();
        let fut = async move {
            let (users, status) = futures::join!(
                api.unary(pb::ListUsersRequest { limit: 500 }, |c, r| async move {
                    c.admin().list_users(r).await
                }),
                api.unary(pb::GetSystemStatusRequest {}, |c, r| async move {
                    c.admin().get_system_status(r).await
                })
            );
            Ok::<_, hz_core::api::ApiError>((users?, status?))
        };
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok((users, status)) => {
                let users = users.users.iter().map(|u| map::user(u, me, &tz)).collect();
                let system = map::system(&status);
                a.stores
                    .account
                    .update(cx, |s, cx| s.set_admin(users, system, cx));
            }
            Err(e) => a.error(e.message, cx),
        });
    }

    /// What the person has on the server (S32 «4 чека за декабрь», S34 «Удалится всё…»): the meals and their
    /// photos from the change feed (every meal, oldest first, paged), the receipts of the year.
    pub(super) fn load_summary(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let today = self.today;
        let tz = self.tz();
        let fut = async move {
            let mut meals: std::collections::HashMap<i64, usize> = Default::default();
            let mut after = 0i64;
            for _ in 0..50 {
                let r = api
                    .unary(
                        pb::ListChangesRequest {
                            after_seq: after,
                            limit: 1000,
                        },
                        |c, r| async move { c.diary().list_changes(r).await },
                    )
                    .await?;
                for m in &r.meals {
                    if m.deleted {
                        meals.remove(&m.meal_id);
                    } else if let Some(meal) = &m.meal {
                        meals.insert(m.meal_id, meal.photos.len());
                    }
                }
                after = r.next_seq.max(after);
                if !r.has_more {
                    break;
                }
            }
            let receipts = api
                .unary(
                    pb::ListReceiptsRequest {
                        days: 365,
                        limit: 100,
                    },
                    |c, r| async move { c.receipts().list_receipts(r).await },
                )
                .await?;
            Ok::<_, hz_core::api::ApiError>((meals, receipts.receipts))
        };
        self.call(cx, fut, move |a, res, cx| {
            let (meals, receipts) = match res {
                Ok(v) => v,
                // S34 says why, with «Повторить», and shows no number it does not know.
                Err(e) => {
                    let err = map::load_error(&e);
                    a.stores
                        .account
                        .update(cx, |s, cx| s.summary_failed(err, cx));
                    return;
                }
            };
            let month = receipts
                .iter()
                .filter(|r| {
                    hz_core::time::opt_ms(&r.purchased_at).is_some_and(|ms| {
                        let d = map::local(ms, &tz).0;
                        d.year() == today.year() && d.month() == today.month()
                    })
                })
                .count();
            let summary = Summary {
                meals: meals.len() as u32,
                photos: meals.values().sum::<usize>() as u32
                    + receipts.iter().map(|r| r.photos.len()).sum::<usize>() as u32,
                receipts: receipts.len() as u32,
                receipts_month: month as u32,
                month: today.month(),
            };
            a.stores
                .account
                .update(cx, |s, cx| s.set_summary(summary, cx));
        });
    }

    /// The meal was written into Health from this device (S21's «Записано в Здоровье»), as last read.
    pub(super) fn written_to_health(&self, meal_id: i64) -> bool {
        self.health_written.contains(&meal_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guard_asks_for_consent_until_its_step_is_behind() {
        let mut ui = UiState::fresh("sub");
        let mut me = pb::Me {
            ai_consent: false,
            ..Default::default()
        };
        assert_eq!(gate_for(&me, &ui), Gate::Consent);
        ui.mark(Step::Consent);
        assert_eq!(gate_for(&me, &ui), Gate::Ready, "«Не сейчас»: limited mode");
        let ui = UiState::fresh("sub");
        me.ai_consent = true;
        assert_eq!(gate_for(&me, &ui), Gate::Ready);
        assert_eq!(
            owner_of(&pb::Me {
                user_id: -1,
                ..Default::default()
            }),
            "user:-1"
        );
        assert_eq!(
            owner_of(&pb::Me {
                sub: "abc".into(),
                ..Default::default()
            }),
            "abc"
        );
    }

    #[test]
    fn health_grants_read_as_toggles() {
        let all = HealthSettings::all();
        let g = HealthGrant {
            granted_write: vec!["nutrition".into()],
            granted_read: vec!["weight".into(), "steps".into()],
        };
        let got = granted(&all, &g);
        assert!(got.write_meals && !got.write_water);
        assert!(got.read_weight && !got.read_workouts && got.read_activity);
        assert_eq!(theme_to(theme_of(Theme::Dark)), Theme::Dark);
    }
}
