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

/// «2 ждут доступа», «1 ждёт доступа».
fn waiting_line(n: usize) -> String {
    match n {
        0 => "заявок нет".into(),
        n => {
            let verb = if fmt::plural_of(n as i64) == fmt::Plural::One {
                "ждёт"
            } else {
                "ждут"
            };
            format!("{} {verb} доступа", fmt::int(n as i64))
        }
    }
}

/// «еда и вода — туда; вес, тренировки, шаги — оттуда»: what the Health switches let through.
pub fn health_line(h: &hz_core::storage::HealthSettings) -> String {
    let mut to = vec![];
    if h.write_meals {
        to.push("еда");
    }
    if h.write_water {
        to.push("вода");
    }
    let mut from = vec![];
    if h.read_weight {
        from.push("вес");
    }
    if h.read_workouts {
        from.push("тренировки");
    }
    if h.read_activity {
        from.push("шаги");
    }
    let join = |v: &[&str]| match v {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} и {b}"),
        _ => v.join(", "),
    };
    match (to.is_empty(), from.is_empty()) {
        (true, true) => "не подключено".into(),
        (false, true) => format!("{} — туда", join(&to)),
        (true, false) => format!("{} — оттуда", join(&from)),
        (false, false) => format!("{} — туда; {} — оттуда", join(&to), join(&from)),
    }
}

/// «через 6 часов, если не трогал».
pub fn auto_confirm_line(hours: u32) -> String {
    format!(
        "через {}, если не трогал",
        count(hours.max(1) as i64, words::HOURS)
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
            "Вернуться можно будет только по коду нового входа. Создай его себе заранее: если других \
             администраторов нет, без кода вернуть доступ сможет лишь тот, у кого есть доступ к самому серверу."
        } else {
            "Вернуться в этот аккаунт можно будет только по коду нового входа, а его создаёт тот, кто ведёт \
             сервер, — командой на самом сервере."
        });
        let (id, title, body, confirm) = match which {
            SettingsDialog::Logout => (
                "logout",
                "Выйти?".to_string(),
                match back {
                    Some(b) => format!("Фото на телефоне и черновики на сервере останутся. {b}"),
                    None => "Фото на телефоне и черновики на сервере останутся.".to_string(),
                },
                Btn::new("logout-confirm", BtnKind::Primary, BtnSize::M)
                    .label("Выйти")
                    .icon(Ic::LogOut)
                    .block()
                    .mark("logout-confirm")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.sign_out(cx))),
            ),
            SettingsDialog::ChangeServer => (
                "change-server",
                "Сменить сервер?".to_string(),
                match back {
                    Some(b) => format!(
                        "Ты выйдешь из аккаунта на этом телефоне. Дневник останется на сервере {}. {b}",
                        server.host
                    ),
                    None => format!(
                        "Ты выйдешь из аккаунта на этом телефоне. Дневник останется на сервере {}, вернуться \
                         можно в любой момент.",
                        server.host
                    ),
                },
                Btn::new("server-change-confirm", BtnKind::Primary, BtnSize::M)
                    .label("Выйти и сменить")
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
                    .label("Сначала создать код для себя")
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
                .label("Отмена")
                .block()
                .mark(cancel_mark)
                .on_click(move |_, w, cx| cancel2(w, cx))
                .into_any_element(),
        );
        let card = dialog(l, &title, &body, buttons);
        modal(l, window, id, cancel, card)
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

        // The profile row: «Саша · норма 2 100 ккал» / «180 см · 84 кг · 41 год · похудеть −15 %».
        let head = match targets {
            Some(t) if !name.is_empty() => format!("{name} · норма {}", fmt::kcal(t.kcal as f64)),
            Some(t) => format!("Норма {}", fmt::kcal(t.kcal as f64)),
            None if !name.is_empty() => format!("{name} · нормы пока нет"),
            None => "Норма не задана".into(),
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
            "напоминания",
            None,
            rows(
                &l,
                vec![
                    SRow::new("settings-reminders", "Напоминания")
                        .icon(Ic::Bell)
                        .min_h(56.)
                        .subtitle(if settings.reminders.enabled {
                            "приёмы пищи, вода, итог дня, черновики"
                        } else {
                            "выключены"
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
            let on = settings.auto_import;
            photo_rows.push(
                SRow::new("settings-auto-import", "Искать еду в галерее")
                    .icon(Ic::Images)
                    .min_h(56.)
                    .subtitle("на телефоне; наружу — только еда, чеки и весы")
                    .trailing(
                        div()
                            .relative()
                            .child(toggle(
                                &l,
                                "settings-auto-import-toggle",
                                "Искать еду в галерее",
                                on,
                                false,
                                move |_, _, cx| {
                                    account.update(cx, |a, cx| a.set_auto_import(!on, cx))
                                },
                            ))
                            .child(marks::mark("settings-auto-import")),
                    ),
            );
        }
        {
            let hours = me.auto_confirm_hours;
            let account = self.account.clone();
            let nav = self.env.nav.clone();
            photo_rows.push(
                SRow::new("settings-auto-confirm", "Подтверждать уверенные сами")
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
                                "Подтверждать уверенные сами",
                                hours > 0,
                                false,
                                move |_, _, cx| {
                                    if hours > 0 {
                                        account.update(cx, |a, cx| a.set_auto_confirm(0, cx));
                                    } else {
                                        nav.update(cx, |n, cx| {
                                            n.open_sheet(Sheet::AutoConfirm, cx)
                                        });
                                    }
                                },
                            ))
                            .child(marks::mark("settings-auto-confirm")),
                    ),
            );
        }
        photo_rows.push(
            SRow::new("settings-health", "Здоровье")
                .icon(Ic::HeartPulse)
                .min_h(56.)
                .subtitle(health_line(&settings.health))
                .chevron()
                .mark("settings-health")
                .on_click(self.push(Route::HealthSettings)),
        );
        photo_rows.push(
            SRow::new("settings-consent", "Согласие на ИИ")
                .icon(Ic::ScanEye)
                .min_h(50.)
                .value_text(if me.ai_consent {
                    "дано"
                } else {
                    "не дано"
                })
                .chevron()
                .mark("settings-consent")
                .on_click(self.push(Route::Consent)),
        );
        let receipts = SRow::new("settings-receipts", "Чеки и покупки")
            .icon(Ic::Receipt)
            .min_h(56.);
        // «4 чека за декабрь» once they are counted; no number before that.
        let receipts = match &summary {
            Some(s) if s.receipts_month > 0 => receipts.subtitle(format!(
                "{} за {}",
                count(s.receipts_month as i64, words::RECEIPTS),
                month_name(s.month)
            )),
            Some(s) => receipts.subtitle(format!("за {} чеков нет", month_name(s.month))),
            None => receipts,
        };
        photo_rows.push(
            receipts
                .chevron()
                .mark("settings-receipts")
                .on_click(self.push(Route::Receipts)),
        );
        let photos = sectioned(&l, "фото и черновики", None, rows(&l, photo_rows));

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
        let theme = SRow::new("settings-theme", "Тема")
            .icon(Ic::SunMoon)
            .min_h(56.);
        // The board's 200 at the end of the row; with large text a full-width line under «Тема», where the
        // three words fit.
        let theme = if l.large_text() {
            theme.min_h(52.).below(control)
        } else {
            theme.trailing(control.w(px(200.)))
        };
        let telegram_sub = match &me.telegram {
            Some(t) => format!(
                "привязан @{} · {} перенесено",
                t.username,
                count(t.meals_moved as i64, words::MEALS)
            ),
            None => "Перенести дневник из бота".into(),
        };
        let mut app_rows = vec![theme];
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
            let mut r = SRow::new("settings-admin", "Админ: люди и объявления")
                .icon(Ic::Users)
                .min_h(56.)
                .subtitle(waiting_line(pending))
                .chevron()
                .mark("settings-admin")
                .on_click(self.push(Route::AdminUsers));
            if let Some(b) = row_badge(&l, pending as u32) {
                r = r.trailing(b.mr(px(2.)));
            }
            app_rows.push(r);
        }
        let app = sectioned(&l, "приложение", None, rows(&l, app_rows));

        let server = self.env.stores.session.read(cx).server.clone();
        let (ask_server, ask_logout) = (self.account.clone(), self.account.clone());
        let exit = rows(
            &l,
            vec![
                SRow::new("settings-server", "Сервер")
                    .icon(Ic::Globe)
                    .min_h(56.)
                    .subtitle(server.settings_line())
                    .value_text("Сменить")
                    .mark("settings-server")
                    .on_click(move |_, _, cx| {
                        ask_server.update(cx, |a, cx| {
                            a.set_dialog(Some(SettingsDialog::ChangeServer), cx)
                        })
                    }),
                SRow::new("settings-logout", "Выйти")
                    .icon(Ic::LogOut)
                    .min_h(50.)
                    .mark("settings-logout")
                    .on_click(move |_, _, cx| {
                        ask_logout
                            .update(cx, |a, cx| a.set_dialog(Some(SettingsDialog::Logout), cx))
                    }),
                SRow::new("settings-delete", "Удалить аккаунт и данные")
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
            .aria_label("Политика конфиденциальности")
            .child(text(&l, CAPTION, p.ink3, "Политика конфиденциальности").text_center())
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
            .child(text(&l, H1, p.ink, "Настройки").px(px(4.)).pb(px(4.)))
            .child(profile_row)
            .child(reminders)
            .child(photos)
            .child(app)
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

// ---------------------------------------------------------------- the hours of «Подтверждать уверенные сами»

/// The sheet of «Подтверждать уверенные сами»: after how many hours a confident draft confirms itself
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
                    format!("через {}", count(h as i64, words::HOURS)).into_any_element(),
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
                "Уверенный черновик без вопросов запишется сам, если ты его не тронешь.",
            ))
            .child(crate::components::surface::group(&l).children(options))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hz_core::storage::HealthSettings;

    #[test]
    fn the_lines_of_the_rows() {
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
    }
}
