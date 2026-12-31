//! The design's account (DESIGN.md §10, `tools/data.py`): Саша, 41, 180 cm, 84 kg, «лёгкий» ×1,4, «похудеть»
//! −15 % → BMR 1 765, расход 2 471, норма 2 100; Telegram linked with 412 meals; an administrator of 14 people,
//! and (a server in local mode, ADR-0002) of its invites.
//! [`answer`] plays the server for `Intent::Account` (the mock backend hands those over), [`stage`] puts the
//! account where the gallery shows each screen of the board.

use std::time::Duration;

use gpui::{App, Context, WeakEntity};
use hz_core::{
    platform::{NotifyAccess, PhotoAccess},
    storage::{HealthSettings, ReminderSettings},
};
use jiff::civil::{Date, date};

use super::account::*;
use crate::{
    design::ThemeChoice,
    fmt::Clock,
    i18n::current,
    shell::routes::ScreenId,
    stores::{Gate, Session, Stores, WeakStores},
};

/// The mock's day: Saturday 26 December 2026.
pub const TODAY: Date = date(2026, 12, 26);
/// The key the bot gave Саша (proto example «HZ7K-3MQ9», board «7K3M-Q9PX»).
pub const KEY: &str = "7K3M-Q9PX";
/// Keys the mock refuses, to see the error states: an expired one and one already linked elsewhere.
pub const KEY_INVALID: &str = "0000-0000";
pub const KEY_LINKED: &str = "1111-1111";

/// Саша's profile.
pub fn profile() -> Profile {
    Profile {
        sex: Some(Sex::Male),
        age: Some(41),
        height_cm: Some(180),
        weight_kg: Some(84.0),
        pal: 1.4,
        goal: Some(Goal::Lose),
        weight_from_health: true,
    }
}

fn device() -> Device {
    Device {
        os: Os::Ios,
        flavor: Flavor::Auto,
        photos: PhotoAccess::Authorized,
        photos_visible: 0,
        photos_delete: true,
        notify: NotifyAccess::Authorized,
        health: HealthAvail::Available,
        phone_zone: "Europe/Berlin".into(),
        app_label: format!("{} 1.0 (42)", crate::i18n::app_name()),
        privacy_url: "https://hvatit.siriusfrk.me/privacy".into(),
        telegram: true,
    }
}

/// Мама's user id among the people of S35 (her sheet on a server in local mode: who brings her back).
pub const MAMA: i64 = 102;

/// The 14 people of S35: two waiting, Саша, Мама, Таня, Костя (blocked) and eight more who came later.
pub fn users() -> Vec<User> {
    let t = TODAY;
    let d = |m: i8, day: i8| date(2026, m, day);
    let w = |day: Date, h: u16, m: u16| When {
        day,
        at: Clock::hm(h, m),
    };
    let user = |id: i64, name: &str, handle: &str, access: Access, created: When| User {
        id,
        name: name.into(),
        handle: handle.into(),
        access,
        is_admin: false,
        is_me: false,
        app: false,
        telegram: true,
        meals_week: 0,
        open_drafts: 0,
        created,
        last_meal: None,
    };
    let mut v = vec![
        user(
            901,
            t!("Лена", "Lena"),
            "@lena_k",
            Access::Pending,
            w(d(12, 25), 21, 14),
        ),
        User {
            app: true,
            telegram: false,
            ..user(
                -902,
                t!("Дима", "Dima"),
                "dima@…",
                Access::Pending,
                w(t, 9, 12),
            )
        },
        User {
            is_admin: true,
            is_me: true,
            app: true,
            meals_week: 26,
            last_meal: Some(t),
            ..user(
                101,
                t!("Саша (ты)", "Sasha (you)"),
                "@sasha",
                Access::Approved,
                w(d(3, 3), 10, 2),
            )
        },
        User {
            meals_week: 17,
            last_meal: Some(d(12, 25)),
            ..user(
                102,
                t!("Мама", "Mom"),
                "@mama_s",
                Access::Approved,
                w(d(3, 10), 19, 40),
            )
        },
        User {
            app: true,
            telegram: false,
            meals_week: 9,
            open_drafts: 2,
            last_meal: Some(t),
            ..user(
                -103,
                t!("Таня", "Tanya"),
                "tanya@…",
                Access::Approved,
                w(d(5, 1), 8, 15),
            )
        },
        User {
            last_meal: Some(d(12, 5)),
            ..user(
                104,
                t!("Костя", "Kostya"),
                "@kostya",
                Access::Blocked,
                w(d(6, 1), 22, 30),
            )
        },
    ];
    // Eight more who came later: 9 of the 14 were active this week, 8 still use the bot.
    // (name in Russian, in English, meals this week, the last meal, a Telegram user); handles are the English names.
    let more: [(&str, &str, u32, Date, bool); 8] = [
        ("Оля", "Olya", 14, t, true),
        ("Игорь", "Igor", 11, t, true),
        ("Вера", "Vera", 8, d(12, 25), true),
        ("Миша", "Misha", 6, d(12, 24), true),
        ("Нина", "Nina", 4, d(12, 23), true),
        ("Паша", "Pasha", 3, d(12, 22), true),
        ("Аня", "Anya", 0, d(12, 10), true),
        ("Гоша", "Gosha", 0, d(11, 28), false),
    ];
    for (i, (ru, en, week, last, telegram)) in more.into_iter().enumerate() {
        let name = current().pick(ru, en);
        let handle = if telegram {
            format!("@{}", en.to_lowercase())
        } else {
            format!("{}@…", en.to_lowercase())
        };
        let i = i as i8;
        v.push(User {
            app: !telegram,
            telegram,
            meals_week: week,
            last_meal: Some(last),
            ..user(
                200 + i as i64,
                name,
                &handle,
                Access::Approved,
                w(d(7 + i / 2, 1 + 3 * i), 12, 0),
            )
        });
    }
    v
}

pub fn admin() -> Admin {
    Admin {
        users: users(),
        system: SystemStatus {
            storage_up: true,
            storage_error: None,
            llm: "Claude".into(),
            queued: 1,
            processing: 0,
        },
        draft: t!(
            "Теперь чеки можно присылать и в PDF — разберу так же, как фото. А в приложении появилось \
             «Повторить» для вчерашнего завтрака.",
            "You can now send receipts as PDFs too: I'll read them just like photos. And the app has \
             “Repeat” for yesterday's breakfast."
        )
        .into(),
        telegram: true,
    }
}

/// Саша after the onboarding: profile 41 · 180 · 84, «лёгкий», «похудеть», linked Telegram, an administrator.
pub fn onboarded() -> AccountData {
    let profile = profile();
    AccountData {
        me: Me {
            is_admin: true,
            telegram: Some(TelegramLink {
                username: "sasha".into(),
                meals_moved: 412,
            }),
            ai_consent: true,
            auto_confirm_hours: 0,
            zone: Zone {
                iana: "Europe/Berlin".into(),
                follows_phone: true,
            },
            targets_set: true,
        },
        targets: derive(&profile).map(Targets::from),
        profile,
        settings: Settings {
            auto_import: true,
            gallery_cleanup: false,
            gallery_deleted: 0,
            reminders: ReminderSettings::default(),
            health: HealthSettings::all(),
            theme: ThemeChoice::System,
            language: hz_core::i18n::LanguageChoice::System,
        },
        device: device(),
        onboarding: Onboarding {
            active: false,
            done: Step::ORDER.to_vec(),
        },
        summary: Some(Summary {
            meals: 412,
            photos: 1263,
            receipts: 38,
            receipts_month: 4,
            month: 12,
        }),
        admin: Some(admin()),
        today: TODAY,
    }
}

/// A newcomer in the onboarding, at `step`: what the earlier steps gave.
pub fn newcomer(step: Step) -> AccountData {
    let mut d = onboarded();
    let before: Vec<Step> = Step::ORDER
        .iter()
        .copied()
        .take_while(|s| *s != step)
        .collect();
    d.me.is_admin = false;
    d.me.telegram = None;
    d.me.targets_set = false;
    d.me.ai_consent = before.contains(&Step::Consent);
    d.targets = None;
    d.admin = None;
    d.device.photos = if before.contains(&Step::Photos) {
        PhotoAccess::Authorized
    } else {
        PhotoAccess::NotDetermined
    };
    d.device.notify = NotifyAccess::NotDetermined;
    d.settings.auto_import = before.contains(&Step::Photos);
    d.summary = Some(Summary {
        meals: 3,
        photos: 11,
        receipts: 0,
        receipts_month: 0,
        month: 12,
    });
    d.onboarding = Onboarding {
        active: true,
        done: before,
    };
    // The wizard's screens show what Саша typed (S10–S12 of the board); before it the profile is empty.
    if step != Step::Targets {
        d.profile = Profile::default();
    }
    d
}

/// The open invites of the family's server (S35b): Мама's, a new login into Саша's account, an unnamed admin's.
pub fn invites() -> Vec<Invite> {
    vec![
        Invite {
            id: 12,
            name: t!("Мама", "Mom").into(),
            admin: false,
            expires: date(2027, 1, 2),
            second_device: false,
        },
        Invite {
            id: 11,
            name: t!("Саша", "Sasha").into(),
            admin: false,
            expires: date(2026, 12, 29),
            second_device: true,
        },
        Invite {
            id: 9,
            name: String::new(),
            admin: true,
            expires: date(2026, 12, 28),
            second_device: false,
        },
    ]
}

/// The invite just made: for Таня (S35d), or a new login into Саша's own account (`existing`, S35g).
pub fn created(name: &str, admin: bool, existing: bool) -> CreatedInvite {
    let code = crate::screens::entry::mock::INVITE;
    CreatedInvite {
        invite: Invite {
            id: 13,
            name: name.into(),
            admin,
            expires: date(2027, 1, 2),
            second_device: existing,
        },
        code: code.into(),
        join_url: format!("https://dnevnik.ivanovy.example/join#code={code}"),
    }
}

fn preview() -> LinkPreview {
    LinkPreview {
        telegram_name: t!("Саша", "Sasha").into(),
        telegram_meals: 412,
        telegram_since: Some(date(2026, 3, 3)),
        app_meals: 3,
        app_water: 2,
        app_activities: 0,
        app_receipts: 0,
    }
}

/// Runs `f` on the store `ms` later, as an answer of the server (never inside `answer` itself: the store is
/// being updated while it sends).
fn later(
    stores: &WeakStores,
    ms: u64,
    cx: &mut App,
    f: impl FnOnce(&mut AccountStore, &WeakEntity<Session>, &mut Context<AccountStore>) + 'static,
) {
    let store = stores.account.clone();
    let session = stores.session.clone();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(ms))
            .await;
        let _ = store.update(cx, |s, cx| f(s, &session, cx));
    })
    .detach();
}

/// Moves the route guard, as the session of the core does when `Me` changes.
fn set_gate(session: &WeakEntity<Session>, gate: Gate, cx: &mut App) {
    let _ = session.update(cx, |s: &mut Session, cx| s.set_gate(gate, cx));
}

fn gate_of(session: &WeakEntity<Session>, cx: &App) -> Option<Gate> {
    session.upgrade().map(|s| s.read(cx).gate)
}

/// The shared `Intent::CheckAccess` (S02 «Проверить ещё раз», the foreground poll): the administrator has opened
/// the access by now, so `GetMe` lets the person in.
pub fn check_access(stores: &WeakStores, cx: &mut App) {
    later(stores, 700, cx, |s, session, cx| {
        s.access_checked(true, cx);
        let next = if s.me.ai_consent {
            Gate::Ready
        } else {
            Gate::Consent
        };
        set_gate(session, next, cx);
    })
}

/// The server's answer to an account intent: after a plausible delay, the way `hz_core` would report it.
pub fn answer(intent: AccountIntent, stores: &WeakStores, cx: &mut App) {
    match intent {
        AccountIntent::SetConsent { on } => {
            later(stores, 400, cx, move |s, _, cx| s.consent_saved(on, cx))
        }
        AccountIntent::StepDone { step, .. } => {
            // Past the consent step (agreed or «Не сейчас») the guard lets the person into the app.
            if step == Step::Consent {
                later(stores, 0, cx, |_, session, cx| {
                    if gate_of(session, cx) == Some(Gate::Consent) {
                        set_gate(session, Gate::Ready, cx);
                    }
                });
            }
        }
        AccountIntent::LinkTelegram { code, confirm } => {
            let result = match code.as_str() {
                KEY_INVALID => Err(LinkError::Invalid),
                KEY_LINKED => Err(LinkError::AlreadyLinked),
                _ => Ok(preview()),
            };
            if confirm {
                let linked = result.map(|p| TelegramLink {
                    username: "sasha".into(),
                    meals_moved: p.telegram_meals,
                });
                later(stores, 900, cx, move |s, session, cx| {
                    let ok = linked.is_ok();
                    if ok {
                        // The bot's diary brings the profile, the targets and its meals and receipts.
                        let full = onboarded();
                        s.me.targets_set = true;
                        s.profile = full.profile.clone();
                        s.wizard.draft = full.profile;
                        s.targets = full.targets;
                        s.summary = full.summary;
                    }
                    s.linked(linked, cx);
                    // A key opens the access at once.
                    if ok && gate_of(session, cx) == Some(Gate::Pending) {
                        let next = if s.me.ai_consent {
                            Gate::Ready
                        } else {
                            Gate::Consent
                        };
                        set_gate(session, next, cx);
                    }
                });
            } else {
                later(stores, 600, cx, move |s, _, cx| {
                    s.link_previewed(&code, result, cx)
                });
            }
        }
        AccountIntent::RequestPhotos => later(stores, 300, cx, |s, _, cx| {
            s.photos_answered(PhotoAccess::Authorized, 0, cx)
        }),
        AccountIntent::RequestHealth { settings } => later(stores, 300, cx, move |s, _, cx| {
            s.health_answered(settings, cx)
        }),
        AccountIntent::RequestNotifications { .. } => later(stores, 300, cx, |s, _, cx| {
            s.notifications_answered(NotifyAccess::Authorized, cx)
        }),
        AccountIntent::PreviewTargets { profile } => {
            if let Some(d) = derive(&profile) {
                later(stores, 250, cx, move |s, _, cx| {
                    s.targets_previewed(&profile, d, cx)
                });
            }
        }
        AccountIntent::SaveProfile { manual, .. } => {
            later(stores, 500, cx, move |s, _, cx| s.profile_saved(manual, cx))
        }
        AccountIntent::DeleteAccount => later(stores, 900, cx, |s, session, cx| {
            s.account_deleted(cx);
            set_gate(session, Gate::SignedOut, cx);
        }),
        AccountIntent::Publish { telegram, .. } => later(stores, 900, cx, move |s, _, cx| {
            let (app, tg) = s
                .admin_view()
                .map(|a| (a.recipients() as u32, a.in_bot() as u32))
                .unwrap_or_default();
            s.published(app, if telegram { tg } else { 0 }, 0, cx)
        }),
        AccountIntent::LoadInvites => {
            later(stores, 300, cx, |s, _, cx| s.set_invites(invites(), cx))
        }
        AccountIntent::CreateInvite { name, admin, whom } => {
            later(stores, 600, cx, move |s, _, cx| {
                s.invite_created(Ok(created(&name, admin, whom.existing())), cx)
            })
        }
        AccountIntent::RevokeInvite { .. } | AccountIntent::ShareInvite { .. } => {}
        AccountIntent::ManageLimitedPhotos
        | AccountIntent::OpenSystemSettings
        | AccountIntent::SetAutoImport { .. }
        | AccountIntent::SetGalleryCleanup { .. }
        | AccountIntent::SetHealth { .. }
        | AccountIntent::InstallHealthConnect
        | AccountIntent::SaveReminders { .. }
        | AccountIntent::SetTimezone { .. }
        | AccountIntent::SetAutoConfirm { .. }
        | AccountIntent::SaveTheme { .. }
        | AccountIntent::SaveLanguage { .. }
        | AccountIntent::OpenUrl { .. }
        | AccountIntent::LoadAdmin
        | AccountIntent::LoadSummary
        | AccountIntent::SetAccess { .. } => {}
    }
}

/// The account of every moment of the mock day outside the gallery: Саша, onboarded.
pub fn apply(stores: &Stores, cx: &mut App) {
    stores.account.update(cx, |s, cx| s.load(onboarded(), cx));
}

/// Puts the account where the gallery shows `screen` (the board's state of each screen).
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    use ScreenId::*;
    let data = match screen {
        S02 | S02b | S03 | S03b => newcomer(Step::Consent),
        S04 => newcomer(Step::Telegram),
        S05 => newcomer(Step::Photos),
        S06 => {
            let mut d = newcomer(Step::Photos);
            d.device.photos = PhotoAccess::Limited;
            d.device.photos_visible = 12;
            d
        }
        S07 => {
            let mut d = newcomer(Step::Photos);
            d.device.os = Os::Android;
            d.device.flavor = Flavor::Play;
            d
        }
        S08 => newcomer(Step::Health),
        S09 => newcomer(Step::Notifications),
        S10 | S11 | S12 => newcomer(Step::Targets),
        _ => onboarded(),
    };
    // What the server says of its bot (the gallery's family server has none): as the live app reads it.
    let bot = !stores.session.read(cx).server.without_bot;
    stores.account.update(cx, |s, cx| {
        s.load(data, cx);
        s.device.telegram = bot;
        match screen {
            S32b => s.set_dialog(Some(SettingsDialog::ChangeServer), cx),
            S32d => s.gallery_cleanup_changed(true, 37, cx),
            S32e => {
                s.device.os = Os::Android;
                s.device.photos_delete = false;
                s.gallery_cleanup_changed(false, 0, cx);
            }
            S32f => s.settings.auto_import = false,
            S32c => s.set_dialog(Some(SettingsDialog::Logout), cx),
            S35b | S35f => s.set_invites(invites(), cx),
            S35c => {
                s.set_invites(invites(), cx);
                s.edit_invite(|f| f.name = t!("Таня", "Tanya").into(), cx);
            }
            S35d => {
                s.set_invites(invites(), cx);
                s.edit_invite(|f| f.name = t!("Таня", "Tanya").into(), cx);
                let c = created(t!("Таня", "Tanya"), false, false);
                s.invite_created(Ok(c), cx);
            }
            S35e => s.set_invites(vec![], cx),
            S35g => {
                s.set_invites(invites(), cx);
                s.open_invite(InviteFor::Me, cx);
                s.invite_created(Ok(created(t!("Саша", "Sasha"), false, true)), cx);
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmt::count;
    use crate::i18n::{Locale, with_locale};
    use crate::shell::routes::Route;

    #[test]
    fn the_wizard_reproduces_the_bots_numbers() {
        with_locale(Locale::Ru, || {
            let d = derive(&profile()).unwrap();
            assert_eq!(
                (d.bmr, d.tdee, d.kcal, d.protein_g, d.fat_g, d.carbs_g),
                (1765, 2471, 2100, 151, 63, 232)
            );
            assert_eq!((d.fiber_g, d.water_ml), (29, 2700));
            assert_eq!(
                d.bmr_line(),
                "Обмен 1\u{202F}765 × 1,4 (лёгкий) = расход 2\u{202F}471"
            );
            let (head, kcal) = d.goal_line();
            assert_eq!(
                head,
                "Расход 2\u{202F}471 \u{2212} 15\u{00A0}% (похудеть) = "
            );
            assert_eq!(kcal, "2\u{202F}100\u{00A0}ккал");
            assert_eq!(d.fiber_note(), "14\u{00A0}г на 1\u{202F}000\u{00A0}ккал");
            assert_eq!(d.water_note(), "33\u{00A0}мл на кг");
            assert_eq!(
                profile().line(),
                "180\u{00A0}см · 84\u{00A0}кг · 41\u{00A0}год · похудеть \u{2212}15\u{00A0}%"
            );
        });
    }

    #[test]
    fn every_factor_and_goal_changes_the_numbers_live() {
        with_locale(Locale::Ru, || {
            let mut p = profile();
            p.pal = 1.55;
            let d = derive(&p).unwrap();
            assert_eq!((d.tdee, d.kcal), (2736, 2325));
            p.goal = Some(Goal::Maintain);
            let d = derive(&p).unwrap();
            assert_eq!(d.kcal, d.tdee);
            assert_eq!(d.goal_line().0, "Расход 2\u{202F}736 (держать вес) = ");
            p.goal = Some(Goal::Gain);
            assert_eq!(
                derive(&p).unwrap().goal_line().0,
                "Расход 2\u{202F}736 + 10\u{00A0}% (набрать) = "
            );
            p.sex = Some(Sex::Female);
            p.goal = Some(Goal::LoseHard);
            p.pal = 1.2;
            let d = derive(&p).unwrap();
            // 10·84 + 6,25·180 − 5·41 − 161 = 1 599; × 1,2 = 1 918,8; × 0,75 = 1 439,1.
            assert_eq!((d.bmr, d.tdee, d.kcal), (1599, 1919, 1439));
            assert_eq!(d.fiber_g, 25, "the floor");
            assert_eq!(d.fiber_note(), "не меньше 25\u{00A0}г");
        });
    }

    #[test]
    fn the_link_preview_counts_what_moves() {
        with_locale(Locale::Ru, || {
            let p = preview();
            assert_eq!(
                p.found(TODAY),
                "Нашёл дневник «Саша»: 412\u{00A0}приёмов пищи с 3\u{00A0}марта, профиль, норма и банк."
            );
            assert_eq!(
                p.moving().unwrap(),
                "Из приложения туда переедут 3\u{00A0}приёма и 2\u{00A0}записи воды, сделанные до привязки."
            );
        });
    }

    #[test]
    fn the_people_list_counts_as_the_board_shows() {
        with_locale(Locale::Ru, || {
            let a = admin();
            assert_eq!((a.total(), a.active_week(), a.pending().len()), (14, 9, 2));
            assert_eq!((a.in_bot(), a.recipients()), (8, 14));
            let p = a.pending();
            assert_eq!(
                p[0].request_line(TODAY),
                "@lena_k · из Telegram · вчера, 21:14"
            );
            assert_eq!(
                p[1].request_line(TODAY),
                "dima@… · из приложения · сегодня, 09:12"
            );
            let o = a.others();
            let names: Vec<&str> = o.iter().take(4).map(|u| u.name.as_str()).collect();
            assert_eq!(names, vec!["Саша (ты)", "Мама", "Таня", "Костя"]);
            assert_eq!(
                o[0].usage_line(TODAY, true),
                "приложение + Telegram · 26\u{00A0}приёмов за неделю"
            );
            assert_eq!(
                o[1].usage_line(TODAY, false),
                "Telegram · 17 за неделю · вчера"
            );
            assert_eq!(
                o[2].usage_line(TODAY, false),
                "приложение · 9 за неделю · 2\u{00A0}черновика ждут"
            );
            assert_eq!(
                o[3].usage_line(TODAY, false),
                "Telegram · последний раз 3\u{00A0}нед. назад"
            );
            assert_eq!(
                a.system.line(),
                "Сервер в порядке · ИИ: Claude · очередь: 1\u{00A0}черновик · фото: хранилище доступно"
            );
            assert_eq!(count(14, PEOPLE), "14\u{00A0}людей");
            assert_eq!(count(8, PERSONS), "8\u{00A0}человек");
            assert_eq!(count(14, PEOPLE_DATIVE), "14\u{00A0}людям");
            assert_eq!(count(1, PEOPLE_DATIVE), "1\u{00A0}человеку");
        });
    }

    #[test]
    fn the_onboarding_walks_its_steps_in_order() {
        with_locale(Locale::Ru, || {
            let d = newcomer(Step::Telegram);
            assert!(d.onboarding.active && d.me.ai_consent);
            assert_eq!(d.onboarding.done, vec![Step::Consent]);
            assert_eq!(Step::Photos.number(), 3);
            let mut dev = d.device.clone();
            assert_eq!(Step::Photos.route(&dev), Route::PhotosAuto);
            dev.os = Os::Android;
            dev.flavor = Flavor::Play;
            assert_eq!(Step::Photos.route(&dev), Route::PhotosShare);
            assert_eq!(newcomer(Step::Consent).profile, Profile::default());
            assert_eq!(newcomer(Step::Targets).profile, profile());
            assert!(!onboarded().onboarding.active);
        });
    }

    #[test]
    fn the_mock_account_reads_in_english() {
        with_locale(Locale::En, || {
            let d = derive(&profile()).unwrap();
            assert_eq!(d.bmr_line(), "BMR 1,765 × 1.4 (light) = burn 2,471");
            assert_eq!(
                d.goal_line(),
                (
                    "Burn 2,471 \u{2212} 15% (lose weight) = ".to_string(),
                    "2,100\u{00A0}kcal".to_string()
                )
            );
            assert_eq!(d.fiber_note(), "14\u{00A0}g per 1,000\u{00A0}kcal");
            assert_eq!(
                preview().moving().unwrap(),
                "Also moving over: 3\u{00A0}meals and 2\u{00A0}water entries you added in the app before linking."
            );
            let a = admin();
            let p = a.pending();
            assert_eq!(
                p[0].request_line(TODAY),
                "@lena_k · from Telegram · yesterday, 21:14"
            );
            let o = a.others();
            let names: Vec<&str> = o.iter().take(4).map(|u| u.name.as_str()).collect();
            assert_eq!(names, vec!["Sasha (you)", "Mom", "Tanya", "Kostya"]);
            assert_eq!(
                o[0].usage_line(TODAY, true),
                "app + Telegram · 26\u{00A0}meals this week"
            );
            assert_eq!(
                o[2].usage_line(TODAY, false),
                "app · 9 this week · 2\u{00A0}drafts waiting"
            );
            assert_eq!(
                o[3].usage_line(TODAY, false),
                "Telegram · last seen 3\u{00A0}weeks ago"
            );
            assert_eq!(
                a.system.line(),
                "Server OK · AI: Claude · queue: 1\u{00A0}draft · photos: storage up"
            );
            assert_eq!(device().app_label, "Stop Overeating 1.0 (42)");
            let c = created("Tanya", false, false);
            assert!(
                c.share_text("Family diary", TODAY)
                    .ends_with("Code: K7QM-3XPV-9DNA, valid once, until January\u{00A0}2, 2027.")
            );
        });
    }
}
