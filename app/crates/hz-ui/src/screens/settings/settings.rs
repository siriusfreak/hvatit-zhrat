//! S32 · Настройки — `/settings` (DESIGN.md §10), the avatar of «Сегодня» opens it.
//!
//! The profile (→ S10–S12), «напоминания» (→ S33), «фото и черновики»: the gallery scan (not in the Play build),
//! confirming confident drafts by themselves (→ a sheet with the hours), Здоровье (→ its switches), the AI consent
//! (→ S03 with «Отозвать согласие»), receipts (→ S29); «приложение»: the theme, Telegram (→ S04), the admin's
//! people and announcements with the count of requests; the server the app talks to («Сменить сервер?»: a dialog,
//! then the sign-out and «Свой сервер», ADR-0002), «Выйти» (a dialog) and the account's deletion (→ S34); the
//! version and the privacy policy. The dialogs are the account store's ([`SettingsDialog`]). On a server in local
//! mode a sign-out closes this device's session for good: both dialogs say that the way back is a code of a new
//! login, and offer an administrator to make one for themselves first. Without a bot on the server (ADR-0002 O8)
//! there is no Telegram row.

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use hz_core::server::AuthMode;

use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::row_badge,
        chrome::avatar,
        col,
        controls::{segmented, toggle},
        overlay::dialog,
        row, text,
    },
    design::{BODY, BODY_M, CAPTION, H1, Look, ThemeChoice, look},
    fmt::{self, count, words},
    icons::Ic,
    marks,
    screens::{
        onboarding::kit::{
            self, Ends, SRow, back_action, back_label, list_end, modal, rows, screen, sectioned,
            top,
        },
        settings::account::{AccountStore, InviteFor, SettingsDialog, month_name},
    },
    shell::{
        Env,
        routes::{Route, Sheet, TargetsStep},
    },
};

/// «3 новых отзыва» / «3 new reports» (ADR-0006).
const NEW_REPORTS: hz_core::format::Forms = hz_core::format::forms(
    ["новый отзыв", "новых отзыва", "новых отзывов"],
    ["new report", "new reports"],
);

/// «2 ждут доступа», «1 ждёт доступа» / «2 waiting for access».
fn waiting_line(n: usize) -> String {
    match n {
        0 => t!("заявок нет", "no requests").into(),
        n => {
            let verb = if fmt::plural_of(n as i64) == fmt::Plural::One {
                "ждёт"
            } else {
                "ждут"
            };
            let n = fmt::int(n as i64);
            tf!("{n} {verb} доступа", "{n} waiting for access")
        }
    }
}

/// «еда и вода — туда; вес, тренировки, шаги — оттуда» / «sends food and water; reads weight, workouts, steps»:
/// what the Health switches let through.
pub fn health_line(h: &hz_core::storage::HealthSettings) -> String {
    let mut to = vec![];
    if h.write_meals {
        to.push(t!("еда", "food"));
    }
    if h.write_water {
        to.push(t!("вода", "water"));
    }
    let mut from = vec![];
    if h.read_weight {
        from.push(t!("вес", "weight"));
    }
    if h.read_workouts {
        from.push(t!("тренировки", "workouts"));
    }
    if h.read_activity {
        from.push(t!("шаги", "steps"));
    }
    let join = |v: &[&str]| match v {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => tf!("{a} и {b}", "{a} and {b}"),
        _ => v.join(", "),
    };
    let (to, from) = (join(&to), join(&from));
    match (to.is_empty(), from.is_empty()) {
        (true, true) => t!("не подключено", "not connected").into(),
        (false, true) => tf!("{to} — туда", "sends {to}"),
        (true, false) => tf!("{from} — оттуда", "reads {from}"),
        (false, false) => tf!("{to} — туда; {from} — оттуда", "sends {to}; reads {from}"),
    }
}

/// «через 6 часов, если не трогал» / «after 6 hours if left alone».
pub fn auto_confirm_line(hours: u32) -> String {
    let hours = count(hours.max(1) as i64, words::HOURS);
    tf!(
        "через {hours}, если не трогал",
        "after {hours} if left alone"
    )
}

/// The hours the sheet offers; the subtitle names 6 while the mode is off (the default when switched on).
pub const AUTO_CONFIRM_HOURS: [u32; 4] = [2, 6, 12, 24];
pub const AUTO_CONFIRM_DEFAULT: u32 = 6;

pub struct SettingsScreen {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl SettingsScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.session, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.containers, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.feedback, |_, _, cx| cx.notify()),
        ];
        Self {
            env,
            account,
            _subs: subs,
        }
    }

    fn push(&self, route: Route) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let nav = self.env.nav.clone();
        move |_, _, cx| nav.update(cx, |n, cx| n.push(route.clone(), cx))
    }

    fn dialog(
        &self,
        which: SettingsDialog,
        l: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cancel: Action = {
            let account = self.account.clone();
            std::rc::Rc::new(move |_, cx| {
                account.update(cx, |a, cx| a.set_dialog(None, cx));
            })
        };
        let account = self.account.clone();
        let cancel2 = cancel.clone();
        let server = self.env.stores.session.read(cx).server.clone();
        let admin = self.account.read(cx).me.is_admin;
        // A server in local mode: the sign-out closes this device's session for good, the way back is a code.
        let back = (server.mode == AuthMode::Local).then_some(if admin {
            t!(
                "Вернуться можно будет только по коду нового входа. Создай его себе заранее: если других \
                 администраторов нет, без кода вернуть доступ сможет лишь тот, у кого есть доступ к самому серверу.",
                "You can only come back with a new sign-in code. Make one for yourself first: if there are no other \
                 admins, without a code only someone with access to the server itself can bring you back."
            )
        } else {
            t!(
                "Вернуться в этот аккаунт можно будет только по коду нового входа, а его создаёт тот, кто ведёт \
                 сервер, — командой на самом сервере.",
                "You can only come back to this account with a new sign-in code, and the person who runs the \
                 server makes it with a command on the server itself."
            )
        });
        let (id, title, body, confirm) = match which {
            SettingsDialog::Logout => (
                "logout",
                t!("Выйти?", "Sign out?").to_string(),
                match back {
                    Some(b) => tf!(
                        "Фото на телефоне и черновики на сервере останутся. {b}",
                        "Photos on the phone and drafts on the server stay. {b}"
                    ),
                    None => t!(
                        "Фото на телефоне и черновики на сервере останутся.",
                        "Photos on the phone and drafts on the server stay."
                    )
                    .to_string(),
                },
                Btn::new("logout-confirm", BtnKind::Primary, BtnSize::M)
                    .label(t!("Выйти", "Sign out"))
                    .icon(Ic::LogOut)
                    .block()
                    .mark("logout-confirm")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.sign_out(cx))),
            ),
            SettingsDialog::ChangeServer => (
                "change-server",
                t!("Сменить сервер?", "Change server?").to_string(),
                {
                    let host = &server.host;
                    match back {
                        Some(b) => tf!(
                            "Ты выйдешь из аккаунта на этом телефоне. Дневник останется на сервере {host}. {b}",
                            "You'll be signed out on this phone. Your diary stays on {host}. {b}"
                        ),
                        None => tf!(
                            "Ты выйдешь из аккаунта на этом телефоне. Дневник останется на сервере {host}, вернуться \
                             можно в любой момент.",
                            "You'll be signed out on this phone. Your diary stays on {host}, and you can come back \
                             any time."
                        ),
                    }
                },
                Btn::new("server-change-confirm", BtnKind::Primary, BtnSize::M)
                    .label(t!("Выйти и сменить", "Sign out and change"))
                    .icon(Ic::LogOut)
                    .block()
                    .mark("server-change-confirm")
                    .on_click(move |_, _, cx| {
                        account.update(cx, |a, cx| a.sign_out_to_change_server(cx))
                    }),
            ),
        };
        let cancel_mark = match which {
            SettingsDialog::Logout => "logout-cancel",
            SettingsDialog::ChangeServer => "server-change-cancel",
        };
        let mut buttons = vec![confirm.into_any_element()];
        // An administrator of a server in local mode makes the code of their way back first.
        if back.is_some() && admin {
            let (account, nav) = (self.account.clone(), self.env.nav.clone());
            buttons.push(
                Btn::new("logout-new-login", BtnKind::Secondary, BtnSize::M)
                    .label(t!(
                        "Сначала создать код для себя",
                        "Make a code for myself first"
                    ))
                    .icon(Ic::KeyRound)
                    .block()
                    .mark("logout-new-login")
                    .on_click(move |_, _, cx| {
                        account.update(cx, |a, cx| {
                            a.set_dialog(None, cx);
                            a.open_invite(InviteFor::Me, cx);
                        });
                        nav.update(cx, |n, cx| n.open_sheet(Sheet::NewLogin, cx));
                    })
                    .into_any_element(),
            );
        }
        buttons.push(
            Btn::new(cancel_mark, BtnKind::Tertiary, BtnSize::M)
                .label(t!("Отмена", "Cancel"))
                .block()
                .mark(cancel_mark)
                .on_click(move |_, w, cx| cancel2(w, cx))
                .into_any_element(),
        );
        let card = dialog(l, &title, &body, buttons);
        modal(l, window, id, cancel, card)
    }
}

/// «Удалять фото записанных приёмов из галереи» (`hz_core::photos::cleanup`): off by default; works only with
/// the gallery search on and where the system deletes a batch behind one confirmation (iOS, Android 11+).
fn gallery_cleanup_row(
    l: &Look,
    settings: &super::model::Settings,
    device: &super::model::Device,
    account: &Entity<AccountStore>,
) -> SRow {
    let title = t!(
        "Удалять фото записанных приёмов из галереи",
        "Delete photos of logged meals from the gallery"
    );
    let available = settings.auto_import && device.photos_delete;
    let on = settings.gallery_cleanup && available;
    let sub = gallery_cleanup_line(settings, device);
    let account = account.clone();
    let now = settings.gallery_cleanup;
    SRow::new("settings-gallery-cleanup", title)
        .icon(Ic::Trash)
        .min_h(56.)
        // Not dimmed when unavailable: the line under it says why, and must stay readable (§9.7); the toggle shows
        // its own disabled state.
        .subtitle(sub)
        .trailing(
            div()
                .relative()
                .child(toggle(
                    l,
                    "settings-gallery-cleanup-toggle",
                    title,
                    on,
                    !available,
                    move |_, _, cx| {
                        if available {
                            account.update(cx, |a, cx| a.set_gallery_cleanup(!now, cx));
                        }
                    },
                ))
                .child(marks::mark("settings-gallery-cleanup")),
        )
}

/// The line under «Удалять фото…»: why it is off, or how the system asks and where the photos go, and the counter.
pub fn gallery_cleanup_line(
    settings: &super::model::Settings,
    device: &super::model::Device,
) -> String {
    use super::model::Os;
    if !settings.auto_import {
        return t!(
            "работает вместе с поиском еды в галерее",
            "works together with finding food in the gallery"
        )
        .into();
    }
    if !device.photos_delete {
        return match device.os {
            Os::Android => t!("нужен Android 11 или новее", "needs Android 11 or newer"),
            _ => t!(
                "на этом устройстве недоступно",
                "not available on this device"
            ),
        }
        .into();
    }
    let how = match device.os {
        Os::Android => t!(
            "спросит раз на пачку · 30\u{a0}дней в корзине",
            "asks once per batch · 30\u{a0}days in the trash"
        ),
        _ => t!(
            "спросит раз на пачку · 30\u{a0}дней в «Недавно удалённых»",
            "asks once per batch · 30\u{a0}days in Recently Deleted"
        ),
    };
    match settings.gallery_deleted {
        0 => how.into(),
        n => {
            let n = n.min(u64::from(u32::MAX)) as u32;
            // «фото» does not decline: one Russian form for every number.
            let count = if n == 1 {
                tf!("удалено {n}\u{a0}фото", "{n}\u{a0}photo deleted")
            } else {
                tf!("удалено {n}\u{a0}фото", "{n}\u{a0}photos deleted")
            };
            format!("{how} · {count}")
        }
    }
}

impl Render for SettingsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (name, letter) = {
            let s = self.env.stores.session.read(cx);
            (s.name.clone(), s.letter())
        };
        let a = self.account.read(cx);
        let me = a.me.clone();
        let profile = a.profile.clone();
        let targets = a.targets;
        let settings = a.settings.clone();
        let device = a.device.clone();
        let summary = a.summary.clone();
        let pending = a.admin_view().map(|ad| ad.pending().len()).unwrap_or(0);
        // The badge of «Админ»: people waiting and new reports (ADR-0006 §7.1).
        let new_reports = {
            let f = self.env.stores.feedback.read(cx);
            if f.supported {
                f.new_count.max(0) as usize
            } else {
                0
            }
        };

        // The profile row: «Саша · норма 2 100 ккал» / «180 см · 84 кг · 41 год · похудеть −15 %».
        let head = match targets {
            Some(t) if !name.is_empty() => {
                let kcal = fmt::kcal(t.kcal as f64);
                tf!("{name} · норма {kcal}", "{name} · target {kcal}")
            }
            Some(t) => {
                let kcal = fmt::kcal(t.kcal as f64);
                tf!("Норма {kcal}", "Target {kcal}")
            }
            None if !name.is_empty() => tf!("{name} · нормы пока нет", "{name} · no target yet"),
            None => t!("Норма не задана", "No target set").into(),
        };
        let line = profile.line();
        let account = self.account.clone();
        let nav = self.env.nav.clone();
        let profile_row = rows(
            &l,
            vec![
                SRow::new("settings-profile", head)
                    .leading(avatar(&l, &letter, 40.))
                    .title_role(BODY_M)
                    .subtitle_opt((!line.is_empty()).then_some(line))
                    .chevron()
                    .min_h(64.)
                    .mark("settings-profile")
                    .on_click(move |_, _, cx| {
                        account.update(cx, |a, cx| a.open_wizard(cx));
                        nav.update(cx, |n, cx| n.push(Route::Targets(TargetsStep::About), cx))
                    }),
            ],
        );

        let reminders = sectioned(
            &l,
            t!("напоминания", "reminders"),
            None,
            rows(
                &l,
                vec![
                    SRow::new("settings-reminders", t!("Напоминания", "Reminders"))
                        .icon(Ic::Bell)
                        .min_h(56.)
                        .subtitle(if settings.reminders.enabled {
                            t!(
                                "приёмы пищи, вода, итог дня, черновики",
                                "meals, water, day summary, drafts",
                            )
                        } else {
                            t!("выключены", "off")
                        })
                        .chevron()
                        .mark("settings-reminders")
                        .on_click(self.push(Route::Reminders)),
                ],
            ),
        );

        // «фото и черновики».
        let mut photo_rows = vec![];
        if !device.play() {
            let account = self.account.clone();
            let nav = self.env.nav.clone();
            let on = settings.auto_import;
            // Without the access Android's dialog comes next, and Google Play wants S05's words before it.
            let explain = !on
                && device.os == crate::screens::settings::account::Os::Android
                && device.photos != hz_core::platform::PhotoAccess::Authorized;
            photo_rows.push(
                SRow::new(
                    "settings-auto-import",
                    t!("Искать еду в галерее", "Find food in the gallery"),
                )
                .icon(Ic::Images)
                .min_h(56.)
                .subtitle(
                    if device.os == crate::screens::settings::account::Os::Android {
                        // Its labels know neither receipts nor scales (FoodRules.kt).
                        t!(
                            "на телефоне, и в фоне; наружу — только фото еды",
                            "on the phone, also in the background; only food photos leave it",
                        )
                    } else {
                        t!(
                            "на телефоне; наружу — только еда, чеки и весы",
                            "on the phone; only food, receipt and scale photos leave it",
                        )
                    },
                )
                .trailing(
                    div()
                        .relative()
                        .child(toggle(
                            &l,
                            "settings-auto-import-toggle",
                            t!("Искать еду в галерее", "Find food in the gallery"),
                            on,
                            false,
                            move |_, _, cx| {
                                if explain {
                                    nav.update(cx, |n, cx| n.push(Route::PhotosAuto, cx));
                                } else {
                                    account.update(cx, |a, cx| a.set_auto_import(!on, cx));
                                }
                            },
                        ))
                        .child(marks::mark("settings-auto-import")),
                ),
            );
            photo_rows.push(gallery_cleanup_row(&l, &settings, &device, &self.account));
        }
        {
            let hours = me.auto_confirm_hours;
            let account = self.account.clone();
            let nav = self.env.nav.clone();
            photo_rows.push(
                SRow::new(
                    "settings-auto-confirm",
                    t!("Записывать уверенные сами", "Auto-log confident drafts"),
                )
                .icon(Ic::CheckCheck)
                .min_h(56.)
                .subtitle(auto_confirm_line(if hours == 0 {
                    AUTO_CONFIRM_DEFAULT
                } else {
                    hours
                }))
                .trailing(
                    div()
                        .relative()
                        .child(toggle(
                            &l,
                            "settings-auto-confirm-toggle",
                            t!("Записывать уверенные сами", "Auto-log confident drafts"),
                            hours > 0,
                            false,
                            move |_, _, cx| {
                                if hours > 0 {
                                    account.update(cx, |a, cx| a.set_auto_confirm(0, cx));
                                } else {
                                    nav.update(cx, |n, cx| n.open_sheet(Sheet::AutoConfirm, cx));
                                }
                            },
                        ))
                        .child(marks::mark("settings-auto-confirm")),
                ),
            );
        }
        // The water containers (ADR-0005 §6.2), on a server that has them.
        let (shown, list) = {
            let c = self.env.stores.containers.read(cx);
            (c.shown(), c.list())
        };
        if shown {
            let line = match list.iter().find(|c| c.is_default) {
                _ if list.is_empty() => {
                    t!("сфотографируй свою бутылку", "photograph your bottle").to_string()
                }
                Some(d) => {
                    let (n, name) = (list.len(), d.name.clone());
                    tf!("{n} · по умолчанию {name}", "{n} · default {name}")
                }
                None => list.len().to_string(),
            };
            photo_rows.push(
                SRow::new(
                    "settings-containers",
                    t!("Ёмкости для воды", "Water containers"),
                )
                .icon(Ic::Milk)
                .min_h(56.)
                .subtitle(line)
                .chevron()
                .mark("settings-containers")
                .on_click(self.push(Route::Containers)),
            );
        }
        photo_rows.push(
            SRow::new("settings-health", t!("Здоровье", "Health"))
                .icon(Ic::HeartPulse)
                .min_h(56.)
                .subtitle(health_line(&settings.health))
                .chevron()
                .mark("settings-health")
                .on_click(self.push(Route::HealthSettings)),
        );
        photo_rows.push(
            SRow::new("settings-consent", t!("Согласие на ИИ", "AI consent"))
                .icon(Ic::ScanEye)
                .min_h(50.)
                .value_text(if me.ai_consent {
                    t!("дано", "given")
                } else {
                    t!("не дано", "not given")
                })
                .chevron()
                .mark("settings-consent")
                .on_click(self.push(Route::Consent)),
        );
        let receipts = SRow::new("settings-receipts", Route::Receipts.title())
            .icon(Ic::Receipt)
            .min_h(56.);
        // «4 чека за декабрь» once they are counted; no number before that.
        let receipts = match &summary {
            Some(s) if s.receipts_month > 0 => {
                let (n, month) = (
                    count(s.receipts_month as i64, words::RECEIPTS),
                    month_name(s.month),
                );
                receipts.subtitle(tf!("{n} за {month}", "{n} in {month}"))
            }
            Some(s) => {
                let month = month_name(s.month);
                receipts.subtitle(tf!("за {month} чеков нет", "no receipts in {month}"))
            }
            None => receipts,
        };
        photo_rows.push(
            receipts
                .chevron()
                .mark("settings-receipts")
                .on_click(self.push(Route::Receipts)),
        );
        let photos = sectioned(
            &l,
            t!("фото и черновики", "photos and drafts"),
            None,
            rows(&l, photo_rows),
        );

        // «приложение».
        let account = self.account.clone();
        let theme_idx = match settings.theme {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        };
        let control = div()
            .relative()
            .child(segmented(
                &l,
                "settings-theme",
                &[
                    ThemeChoice::System.label(),
                    ThemeChoice::Light.label(),
                    ThemeChoice::Dark.label(),
                ],
                theme_idx,
                move |i, _, cx| {
                    let t = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][i];
                    account.update(cx, |a, cx| a.set_theme(t, cx))
                },
            ))
            .child(marks::mark("settings-theme"));
        let theme = SRow::new("settings-theme", t!("Тема", "Theme"))
            .icon(Ic::SunMoon)
            .min_h(56.);
        // The board's 200 at the end of the row; with large text or on a narrow phone (under 360 pt the title
        // would be squeezed to a letter a line) a full-width line under «Тема», where the three words fit.
        let narrow = f32::from(window.viewport_size().width) < 360.;
        let theme = if l.large_text() || narrow {
            theme.min_h(52.).below(control)
        } else {
            theme.trailing(control.w(px(200.)))
        };
        // «Язык / Language»: System / Русский / English (ADR-0003), applied at once. The title is in both
        // languages, so it is found whatever language the screen is in; the control under it, as «Тема» with
        // large text, because three words do not fit at the row's end.
        let account = self.account.clone();
        let lang_idx = hz_core::i18n::LanguageChoice::ALL
            .iter()
            .position(|c| *c == settings.language)
            .unwrap_or(0);
        let lang_control = div()
            .relative()
            .child(segmented(
                &l,
                "settings-language",
                &crate::i18n::choice_labels(),
                lang_idx,
                move |i, _, cx| {
                    let c = hz_core::i18n::LanguageChoice::ALL[i];
                    account.update(cx, |a, cx| a.set_language(c, cx))
                },
            ))
            .child(marks::mark("settings-language"));
        let language = SRow::new("settings-language", crate::i18n::ROW_TITLE)
            .icon(Ic::Globe)
            .min_h(52.)
            .below(lang_control);
        let telegram_sub = match &me.telegram {
            Some(t) => {
                let (user, moved) = (&t.username, count(t.meals_moved as i64, words::MEALS));
                tf!(
                    "привязан @{user} · {moved} перенесено",
                    "linked to @{user} · {moved} moved"
                )
            }
            None => t!(
                "Перенести дневник из бота",
                "Move your diary over from the bot"
            )
            .into(),
        };
        let mut app_rows = vec![theme, language];
        // The import key comes from the server's bot: a server without one has no Telegram here.
        if device.telegram {
            app_rows.push(
                SRow::new("settings-telegram", "Telegram")
                    .icon(Ic::KeyRound)
                    .min_h(56.)
                    .subtitle(telegram_sub)
                    .chevron()
                    .mark("settings-telegram")
                    .on_click(self.push(Route::Telegram { code: None })),
            );
        }
        if me.is_admin {
            let mut r = SRow::new(
                "settings-admin",
                t!(
                    "Админ: люди и объявления",
                    "Admin: people and announcements"
                ),
            )
            .icon(Ic::Users)
            .min_h(56.)
            .subtitle(if new_reports > 0 {
                let r = count(new_reports as i64, NEW_REPORTS);
                format!("{} · {r}", waiting_line(pending))
            } else {
                waiting_line(pending)
            })
            .chevron()
            .mark("settings-admin")
            .on_click(self.push(Route::AdminUsers));
            if let Some(b) = row_badge(&l, (pending + new_reports) as u32) {
                r = r.trailing(b.mr(px(2.)));
            }
            app_rows.push(r);
        }
        let app = sectioned(&l, t!("приложение", "app"), None, rows(&l, app_rows));
        let help = help_section(&l, &self.env, &device, cx);

        let server = self.env.stores.session.read(cx).server.clone();
        let (ask_server, ask_logout) = (self.account.clone(), self.account.clone());
        let exit = rows(
            &l,
            vec![
                SRow::new("settings-server", t!("Сервер", "Server"))
                    .icon(Ic::Globe)
                    .min_h(56.)
                    .subtitle(server.settings_line())
                    .value_text(t!("Сменить", "Change"))
                    .mark("settings-server")
                    .on_click(move |_, _, cx| {
                        ask_server.update(cx, |a, cx| {
                            a.set_dialog(Some(SettingsDialog::ChangeServer), cx)
                        })
                    }),
                SRow::new("settings-logout", t!("Выйти", "Sign out"))
                    .icon(Ic::LogOut)
                    .min_h(50.)
                    .mark("settings-logout")
                    .on_click(move |_, _, cx| {
                        ask_logout
                            .update(cx, |a, cx| a.set_dialog(Some(SettingsDialog::Logout), cx))
                    }),
                SRow::new(
                    "settings-delete",
                    t!("Удалить аккаунт и данные", "Delete account and data"),
                )
                .icon(Ic::Trash)
                .danger()
                .min_h(50.)
                .mark("settings-delete")
                .on_click(self.push(Route::DeleteAccount)),
            ],
        );

        // «Хватит жрать 1.0 (42) · Политика конфиденциальности»: one centred line as on the board; when it does not
        // fit (a narrow phone, large text) the link wraps under the version as a whole, never letter by letter.
        let account = self.account.clone();
        let privacy = device.privacy_url.clone();
        let has_privacy = !privacy.is_empty();
        let link = div()
            .id("settings-privacy")
            .relative()
            .py(px(13.))
            .my(px(-13.))
            .cursor_pointer()
            .role(Role::Link)
            .aria_label(t!("Политика конфиденциальности", "Privacy policy"))
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!("Политика конфиденциальности", "Privacy policy"),
                )
                .text_center(),
            )
            .child(marks::mark("settings-privacy"))
            .on_click(move |_, _, cx| account.update(cx, |a, cx| a.open_url(&privacy, cx)));
        let footer = if !has_privacy {
            // A server without a page of its own to open (or none the app may open): the version alone.
            row()
                .justify_center()
                .pt(px(6.))
                .child(text(&l, CAPTION, p.ink3, device.app_label.clone()).text_center())
        } else if l.large_text() {
            col()
                .items_center()
                .gap(px(4.))
                .pt(px(6.))
                .child(text(&l, CAPTION, p.ink3, device.app_label.clone()).text_center())
                .child(link)
        } else {
            row()
                .flex_wrap()
                .justify_center()
                .pt(px(6.))
                .child(
                    text(&l, CAPTION, p.ink3, format!("{} · ", device.app_label))
                        .flex_none()
                        .whitespace_nowrap(),
                )
                .child(link)
        };

        let body = col()
            .px(px(16.))
            .pb(px(list_end(cx, 40.)))
            .gap(px(8.))
            .child(
                text(&l, H1, p.ink, Route::Settings.title())
                    .px(px(4.))
                    .pb(px(4.)),
            )
            .child(profile_row)
            .child(reminders)
            .child(photos)
            .child(app)
            .children(help)
            .child(exit)
            .child(footer);
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::Settings, cx),
                back_action(&self.env),
            )),
            "",
            None,
        );
        let open = self.account.read(cx).dialog;
        let dialog = open.map(|d| self.dialog(d, &l, window, cx));
        screen("settings", &l, top_bar, body, cx).children(dialog)
    }
}

/// «помощь» (ADR-0006 §9): «Сообщить о проблеме» (the sheet, or the support contact on a server without reports),
/// «Встряхнуть, чтобы сообщить» (a phone that can tell a shake, a server with reports), «Показать тур снова».
fn help_section(
    l: &Look,
    env: &Env,
    device: &crate::screens::settings::account::Device,
    cx: &App,
) -> Option<gpui::Div> {
    let f = env.stores.feedback.read(cx);
    let mut v = vec![];
    if f.reachable() {
        let env2 = env.clone();
        v.push(
            SRow::new(
                "settings-report",
                t!("Сообщить о проблеме", "Report a problem"),
            )
            .icon(Ic::MessageCircle)
            .min_h(56.)
            .subtitle(if f.supported {
                t!(
                    "снимок экрана и сведения — покажу до отправки",
                    "a screenshot and app details, shown before sending"
                )
            } else {
                t!(
                    "напишу в поддержку сервера",
                    "write to the server's support"
                )
            })
            .chevron()
            .mark("settings-report")
            .on_click(move |_, _, cx| crate::screens::feedback::open_from_settings(&env2, cx)),
        );
    }
    if f.supported && f.shake_supported {
        let on = f.shake_on;
        let store = env.stores.feedback.clone();
        let ios = device.os == crate::screens::settings::account::Os::Ios;
        v.push(
            SRow::new(
                "settings-shake",
                t!("Встряхнуть, чтобы сообщить", "Shake to report"),
            )
            .icon(Ic::Vibrate)
            .min_h(56.)
            .subtitle(if ios {
                t!(
                    "открою «Сообщить о проблеме», если включено «Встряхивание для отмены»",
                    "opens «Report a problem» if «Shake to Undo» is on"
                )
            } else {
                t!("открою «Сообщить о проблеме»", "opens «Report a problem»")
            })
            .trailing(
                div()
                    .relative()
                    .child(toggle(
                        l,
                        "settings-shake-toggle",
                        t!("Встряхнуть, чтобы сообщить", "Shake to report"),
                        on,
                        false,
                        move |_, _, cx| store.update(cx, |s, cx| s.set_shake_on(!on, cx)),
                    ))
                    .child(marks::mark("settings-shake")),
            ),
        );
    }
    let env3 = env.clone();
    v.push(
        SRow::new(
            "settings-tour",
            t!("Показать тур снова", "Show the tour again"),
        )
        .icon(Ic::Sparkles)
        .min_h(50.)
        .chevron()
        .mark("settings-tour")
        .on_click(move |_, _, cx| crate::screens::feedback::tour::replay(&env3, cx)),
    );
    Some(sectioned(l, t!("помощь", "help"), None, rows(l, v)))
}

// ---------------------------------------------------------------- the hours of «Записывать уверенные сами»

/// The sheet of «Записывать уверенные сами»: after how many hours a confident draft confirms itself
/// (`UpdateMe(auto_confirm_set, hours)`).
pub struct AutoConfirmSheet {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl AutoConfirmSheet {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![cx.observe(&account, |_, _, cx| cx.notify())];
        Self {
            env,
            account,
            _subs: subs,
        }
    }
}

impl Render for AutoConfirmSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        // Switching the mode on opens this sheet: the hours the row promised («через 6 часов») are chosen already,
        // a tap on them saves them.
        let current = match self.account.read(cx).me.auto_confirm_hours {
            0 => AUTO_CONFIRM_DEFAULT,
            h => h,
        };
        let options: Vec<_> = AUTO_CONFIRM_HOURS
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let account = self.account.clone();
                let nav = self.env.nav.clone();
                let h = *h;
                kit::radio(
                    &l,
                    &format!("auto-confirm-{h}"),
                    {
                        let hours = count(h as i64, words::HOURS);
                        tf!("через {hours}", "after {hours}").into_any_element()
                    },
                    None,
                    current == h,
                    Ends::of(i, AUTO_CONFIRM_HOURS.len()),
                    move |_, _, cx| {
                        account.update(cx, |a, cx| a.set_auto_confirm(h, cx));
                        nav.update(cx, |n, cx| n.close_sheet(cx));
                    },
                )
                .into_any_element()
            })
            .collect();
        col()
            .gap(px(12.))
            .pb(px(8.))
            .child(text(
                &l,
                BODY,
                p.ink2,
                t!(
                    "Уверенный черновик без вопросов запишется сам, если ты его не тронешь.",
                    "A confident draft with no questions saves itself if you leave it alone.",
                ),
            ))
            .child(crate::components::surface::group(&l).children(options))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};
    use hz_core::storage::HealthSettings;

    #[test]
    fn the_lines_of_the_rows() {
        with_locale(Locale::Ru, || {
            assert_eq!(waiting_line(2), "2 ждут доступа");
            assert_eq!(waiting_line(1), "1 ждёт доступа");
            assert_eq!(waiting_line(0), "заявок нет");
            assert_eq!(
                health_line(&HealthSettings::all()),
                "еда и вода — туда; вес, тренировки, шаги — оттуда"
            );
            assert_eq!(
                health_line(&HealthSettings {
                    write_meals: true,
                    read_weight: true,
                    ..HealthSettings::default()
                }),
                "еда — туда; вес — оттуда"
            );
            assert_eq!(health_line(&HealthSettings::default()), "не подключено");
            assert_eq!(auto_confirm_line(6), "через 6\u{00A0}часов, если не трогал");
            assert_eq!(auto_confirm_line(2), "через 2\u{00A0}часа, если не трогал");
        });
    }

    #[test]
    fn the_lines_of_the_rows_in_english() {
        with_locale(Locale::En, || {
            assert_eq!(waiting_line(2), "2 waiting for access");
            assert_eq!(waiting_line(1), "1 waiting for access");
            assert_eq!(waiting_line(0), "no requests");
            assert_eq!(
                health_line(&HealthSettings::all()),
                "sends food and water; reads weight, workouts, steps"
            );
            assert_eq!(
                health_line(&HealthSettings {
                    read_weight: true,
                    ..HealthSettings::default()
                }),
                "reads weight"
            );
            assert_eq!(health_line(&HealthSettings::default()), "not connected");
            assert_eq!(auto_confirm_line(1), "after 1\u{00A0}hour if left alone");
            assert_eq!(auto_confirm_line(6), "after 6\u{00A0}hours if left alone");
        });
    }

    #[test]
    fn the_gallery_cleanup_line_in_both_languages() {
        use crate::screens::settings::mock;
        let data = mock::onboarded();
        let (mut settings, mut device) = (data.settings, data.device);
        with_locale(Locale::Ru, || {
            assert_eq!(
                gallery_cleanup_line(&settings, &device),
                "спросит раз на пачку · 30\u{a0}дней в «Недавно удалённых»"
            );
            settings.gallery_deleted = 37;
            assert!(gallery_cleanup_line(&settings, &device).ends_with(" · удалено 37\u{a0}фото"));
            device.os = super::super::model::Os::Android;
            assert!(gallery_cleanup_line(&settings, &device).contains("в корзине"));
            device.photos_delete = false;
            assert_eq!(
                gallery_cleanup_line(&settings, &device),
                "нужен Android 11 или новее"
            );
            settings.auto_import = false;
            assert_eq!(
                gallery_cleanup_line(&settings, &device),
                "работает вместе с поиском еды в галерее"
            );
        });
        let data = mock::onboarded();
        let (mut settings, device) = (data.settings, data.device);
        with_locale(Locale::En, || {
            settings.gallery_deleted = 1;
            assert_eq!(
                gallery_cleanup_line(&settings, &device),
                "asks once per batch · 30\u{a0}days in Recently Deleted · 1\u{a0}photo deleted"
            );
            settings.gallery_deleted = 2;
            assert!(gallery_cleanup_line(&settings, &device).ends_with("2\u{a0}photos deleted"));
        });
    }
}
