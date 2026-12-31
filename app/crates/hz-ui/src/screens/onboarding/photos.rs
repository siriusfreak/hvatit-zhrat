//! S05 · Фото: автопоиск, S06 · только выбранные / нет доступа, S07 · через «Поделиться» (the Android `play`
//! flavor) (DESIGN.md §10, step 3 of the onboarding).
//!
//! S05: what leaves the phone, drawn (food, receipts and scales go to the server with a check; the cat, the sunset,
//! the screenshot and the document stay, dimmed under a lock; on Android, whose labels know neither receipts nor
//! scales, only food goes), the three promises, the hint (iOS: «Полный доступ»; Android: that the search also runs in
//! the background and where the food photos go, which Google Play wants said before the system asks), «Разрешить доступ к фото» (`photos.request`) or «Добавлять фото вручную». A limited or denied answer
//! leads to S06: why the scan cannot work and the two ways out (Settings, or manually). S07 asks for nothing: the
//! Play build reads no gallery, photos come through the camera and «Поделиться».

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use hz_core::platform::PhotoAccess;

use crate::{
    components::{Btn, BtnKind, BtnSize, col, row, surface::card, text},
    design::{BODY, BODY_M, CAPTION, H1, Look, R_MD, look},
    fmt::{self, forms},
    i18n,
    icons::{Ic, icon, icon_w},
    screens::{
        onboarding::{
            flow,
            kit::{
                self, Brand, SRow, art_photo, bottom, brand_tile, centred, dots, note, promise,
                rows, screen_with, top,
            },
        },
        settings::account::{AccountEvent, AccountStore, Busy, Os, Step},
    },
    shell::{Env, routes::Route},
};

/// «снимок / снимка / снимков».
const SHOTS: fmt::Forms = forms(["снимок", "снимка", "снимков"], ["shot", "shots"]);

/// S07's note: where the version that finds food in the gallery by itself comes from. A build with its own server
/// (`HZ_SERVER`) names that server's site; a build without one cannot know it.
fn auto_version_note(server: &str) -> String {
    match hz_core::server::ServerAddr::parse(server) {
        Ok(addr) => tf!(
            "Автопоиск в галерее есть в версии с сайта {}.",
            "The version from {} finds food in the gallery by itself.",
            addr.host()
        ),
        Err(_) => t!(
            "Автопоиск в галерее есть в версии приложения не из Google Play.",
            "Versions outside Google Play find food in your gallery by themselves."
        )
        .into(),
    }
}

/// What a tile of the S05 grid says: goes to the server, or stays on the phone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Goes,
    Stays,
}

/// The grid of S05: what the phone recognises and sends, and what it leaves alone.
const GRID: [(&str, Fate); 8] = [
    ("borscht", Fate::Goes),
    ("cat", Fate::Stays),
    ("receipt", Fate::Goes),
    ("sunset", Fate::Stays),
    ("scale", Fate::Goes),
    ("screen", Fate::Stays),
    ("salad", Fate::Goes),
    ("doc", Fate::Stays),
];

/// The same on Android: ML Kit's labels find neither receipts nor scales (`FoodRules.kt`), so none is promised.
const GRID_ANDROID: [(&str, Fate); 8] = [
    ("borscht", Fate::Goes),
    ("cat", Fate::Stays),
    ("syrniki", Fate::Goes),
    ("sunset", Fate::Stays),
    ("salad", Fate::Goes),
    ("screen", Fate::Stays),
    ("eclair", Fate::Goes),
    ("doc", Fate::Stays),
];

/// A tile with its badge: `accent` with a check for what goes, `photo_chip` with a lock for what stays (dimmed).
fn grid_tile(l: &Look, name: &str, fate: Fate, size: f32) -> AnyElement {
    let p = l.p;
    let badge = div()
        .absolute()
        .right(px(5.))
        .top(px(5.))
        .size(px(22.))
        .rounded(px(11.))
        .flex()
        .items_center()
        .justify_center();
    let badge = match fate {
        Fate::Goes => badge
            .bg(p.accent)
            .child(icon_w(Ic::Check, 14., 3., p.accent_on)),
        Fate::Stays => badge
            .bg(p.photo_chip)
            .child(icon_w(Ic::Lock, 12., 2.6, p.photo_label)),
    };
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(
            div()
                .size_full()
                .opacity(if fate == Fate::Goes { 1. } else { 0.55 })
                .child(art_photo(name, size, R_MD)),
        )
        .child(badge)
        .into_any_element()
}

/// A tile the app cannot see (S06): `subtle` with `eye-off`.
fn hidden_tile(l: &Look, size: f32) -> AnyElement {
    let p = l.p;
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(R_MD))
        .bg(p.subtle)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Ic::EyeOff, 18., p.ink3))
        .into_any_element()
}

pub struct PhotosScreen {
    env: Env,
    account: Entity<AccountStore>,
    pub route: Route,
    /// The access known last: S06 goes on by itself when it becomes full.
    access: PhotoAccess,
    _subs: Vec<Subscription>,
}

impl PhotosScreen {
    pub fn new(env: Env, route: Route, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&account, |this, _, cx| {
                this.access_changed(cx);
                cx.notify();
            }),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if *ev == AccountEvent::PhotosAnswered(PhotoAccess::Authorized)
                    && matches!(this.route, Route::PhotosLimited { .. })
                    && flow::on_top(&this.env, &this.route, cx)
                {
                    this.next(cx);
                } else if let AccountEvent::PhotosAnswered(access) = ev
                    && this.route == Route::PhotosAuto
                    && flow::on_top(&this.env, &Route::PhotosAuto, cx)
                {
                    match access {
                        PhotoAccess::Authorized => this.next(cx),
                        PhotoAccess::Limited => this.env.nav.update(cx, |n, cx| {
                            n.push(Route::PhotosLimited { denied: false }, cx)
                        }),
                        _ => this.env.nav.update(cx, |n, cx| {
                            n.push(Route::PhotosLimited { denied: true }, cx)
                        }),
                    }
                }
            }),
        ];
        let access = account.read(cx).device.photos;
        Self {
            env,
            account,
            route,
            access,
            _subs: subs,
        }
    }

    /// S06: the full access given in the system's settings turns the search on (nothing is asked again), and the
    /// answer closes the screen.
    fn access_changed(&mut self, cx: &mut Context<Self>) {
        let now = self.account.read(cx).device.photos;
        let was = std::mem::replace(&mut self.access, now);
        if now == PhotoAccess::Authorized
            && was != now
            && matches!(self.route, Route::PhotosLimited { .. })
            && flow::on_top(&self.env, &self.route, cx)
            && !self.account.read(cx).is_busy(Busy::Photos)
        {
            self.account.update(cx, |a, cx| a.request_photos(cx));
        }
    }

    /// The step is behind: the onboarding goes on, or Settings gets its screen back.
    fn next(&mut self, cx: &mut Context<Self>) {
        if flow::onboarding(&self.env, cx) {
            flow::advance(&self.env, Step::Photos, cx);
        } else {
            // S06 lies over S05 here: both are answered.
            let limited = matches!(self.route, Route::PhotosLimited { .. });
            self.env.nav.update(cx, |n, cx| {
                n.back(cx);
                if limited && n.stack().last() == Some(&Route::PhotosAuto) {
                    n.back(cx);
                }
            });
        }
    }

    /// Without the scan: auto-import off, the photos come through «+» and «Поделиться».
    fn manually(&mut self, cx: &mut Context<Self>) {
        self.account
            .update(cx, |a, cx| a.set_auto_import(false, cx));
        self.next(cx);
    }

    fn top_bar(&self, l: &Look, dotted: bool, cx: &Context<Self>) -> gpui::Div {
        let onboarding = flow::onboarding(&self.env, cx);
        top(
            l,
            kit::back(&self.env, &self.route, cx),
            "",
            (onboarding && dotted).then(|| dots(l, Step::Photos)),
        )
    }

    fn auto(&mut self, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let l = look(cx);
        let p = l.p;
        let (busy, os) = {
            let a = self.account.read(cx);
            (a.is_busy(Busy::Photos), a.device.os)
        };
        let android = os == Os::Android;
        let tiles = if android { &GRID_ANDROID } else { &GRID };
        let grid = row()
            .flex_wrap()
            .justify_center()
            .gap(px(8.))
            .children(tiles.iter().map(|(n, f)| grid_tile(&l, n, *f, 80.)));
        let legend = row()
            .flex_wrap()
            .justify_center()
            .gap_x(px(14.))
            .gap_y(px(4.))
            .mt(px(8.))
            .child(
                row()
                    .gap(px(4.))
                    .child(icon(Ic::CircleCheck, 14., p.accent_ink))
                    .child(text(
                        &l,
                        CAPTION,
                        p.ink3,
                        if android {
                            t!("фото еды — на сервер", "food photos: to the server")
                        } else {
                            t!(
                                "еда, чеки, весы — на сервер",
                                "food, receipt and scale photos: to the server"
                            )
                        },
                    )),
            )
            .child(
                row()
                    .gap(px(4.))
                    .child(icon(Ic::Lock, 14., p.ink3))
                    .child(text(
                        &l,
                        CAPTION,
                        p.ink3,
                        t!("остальное — здесь", "the rest: stays here"),
                    )),
            );
        let hint = match os {
            Os::Ios => Some(t!(
                "В окне iOS выбери «Разрешить полный доступ»: с «выбранными фото» новые снимки не найдутся.",
                "In the iOS dialog choose “Allow Full Access”: with “Limit Access” new shots won't be found."
            )),
            Os::Android => Some(t!(
                "Ищу новые снимки и когда приложение закрыто. Фото еды отправляю на сервер, там их разбирает ИИ. Для этого нужен доступ ко всем фото.",
                "I look for new shots even when the app is closed. Food photos go to the server, where an AI reads them. This needs access to all photos."
            )),
            Os::Desktop => None,
        };
        let hint = hint.map(|words| {
            row()
                .items_start()
                .gap(px(8.))
                .mt(px(12.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(R_MD))
                .bg(p.subtle)
                .child(div().pt(px(1.)).child(icon(Ic::Info, 16., p.ink2)))
                .child(text(&l, CAPTION, p.ink2, words).flex_1())
        });
        let account = self.account.clone();
        let manual = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.manually(cx));
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(4.))
            .child(grid)
            .child(legend)
            .child(
                text(
                    &l,
                    H1,
                    p.ink,
                    t!("Еду в галерее найду сам", "I'll find food in your gallery"),
                )
                .mt(px(14.)),
            )
            .child(
                col()
                    .gap(px(10.))
                    .mt(px(12.))
                    .child(promise(
                        &l,
                        Ic::ScanEye,
                        t!(
                            "Смотрю фото на телефоне, без интернета",
                            "I look at photos on the phone, offline"
                        ),
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::CheckCheck,
                        t!(
                            "Записываешь ты: каждый приём ждёт твоего «Записать»",
                            "You do the logging: every meal waits for your “Log”"
                        ),
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::Calendar,
                        t!(
                            "Начинаю с сегодняшних снимков, старые не трогаю",
                            "I start with today's shots and leave older ones alone"
                        ),
                        None,
                    )),
            )
            .children(hint);
        let foot = bottom(cx, 20., 40.)
            .child(
                Btn::new("photos-allow", BtnKind::Primary, BtnSize::L)
                    .label(t!("Разрешить доступ к фото", "Allow photo access"))
                    .block()
                    .busy(busy)
                    .mark("photos-allow")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.request_photos(cx))),
            )
            .child(centred(
                Btn::new("photos-manual", BtnKind::Tertiary, BtnSize::M)
                    .label(t!("Добавлять фото вручную", "Add photos by hand"))
                    .mark("photos-manual")
                    .on_click(manual),
            ));
        (body, foot)
    }

    fn limited(&mut self, denied: bool, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let l = look(cx);
        let p = l.p;
        let (visible, android) = {
            let d = &self.account.read(cx).device;
            (d.photos_visible, d.os == Os::Android)
        };
        let mut tiles: Vec<AnyElement> = vec![];
        if !denied {
            for name in ["borscht", "salad", "syrniki"] {
                tiles.push(grid_tile(&l, name, Fate::Goes, 64.));
            }
        }
        while tiles.len() < 8 {
            tiles.push(hidden_tile(&l, 64.));
        }
        let (title, body) = if denied {
            (
                t!("Доступа к фото нет", "No access to photos"),
                t!(
                    "Галерея закрыта для приложения — новые фото еды искать негде.",
                    "The gallery is closed to the app, so there's nowhere to look for new food photos."
                )
                .to_string(),
            )
        } else {
            (
                t!(
                    "Видно только выбранные фото",
                    "Only selected photos are visible"
                ),
                {
                    let shots = fmt::count(visible.max(1) as i64, SHOTS);
                    tf!(
                        "Ты открыл {shots}. Новые фото еды туда не попадут — искать их будет негде.",
                        "You shared {shots}. New food photos won't get in there, so there's nowhere to look."
                    )
                },
            )
        };
        let account = self.account.clone();
        let mut group = vec![
            SRow::new("photos-settings", t!("Открыть настройки", "Open Settings"))
                .icon(Ic::Settings)
                .subtitle(if android {
                    t!(
                        "Разрешения, «Фото и видео», доступ ко всем",
                        "Permissions, Photos and videos, all photos"
                    )
                } else {
                    t!("Фото, затем «Полный доступ»", "Photos, then “Full Access”")
                })
                .chevron()
                .mark("photos-settings")
                .on_click(move |_, _, cx| account.update(cx, |a, cx| a.open_system_settings(cx))),
        ];
        if !denied {
            let account = self.account.clone();
            group.push(
                SRow::new("photos-more", t!("Выбрать ещё фото", "Select more photos"))
                    .icon(Ic::Images)
                    .subtitle(t!(
                        "поможет только с теми, что уже сняты",
                        "helps only with shots already taken"
                    ))
                    .chevron()
                    .mark("photos-more")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.manage_limited(cx))),
            );
        }
        let account = self.account.clone();
        let manual = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.manually(cx));
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(row().flex_wrap().gap(px(8.)).w(px(280.)).children(tiles))
            .child(text(&l, H1, p.ink, title).mt(px(22.)))
            .child(text(&l, BODY, p.ink2, body).mt(px(8.)))
            .child(rows(&l, group).mt(px(20.)))
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "Совсем без доступа тоже можно: камера, «Из галереи» и «Поделиться» работают и так, просто без автопоиска.",
                        "No access at all works too: the camera, “From your gallery” and Share still work, just without auto-find."
                    ),
                )
                .mt(px(14.)),
            );
        let foot = bottom(cx, 20., 40.)
            .child(
                Btn::new("photos-open-settings", BtnKind::Primary, BtnSize::L)
                    .label(t!("Открыть настройки", "Open Settings"))
                    .block()
                    .mark("photos-open-settings")
                    .on_click(move |_, _, cx| {
                        account.update(cx, |a, cx| a.open_system_settings(cx))
                    }),
            )
            .child(centred(
                Btn::new("photos-continue", BtnKind::Tertiary, BtnSize::M)
                    .label(t!("Продолжить вручную", "Continue by hand"))
                    .mark("photos-continue")
                    .on_click(manual),
            ));
        (body, foot)
    }

    fn share(&mut self, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let l = look(cx);
        let p = l.p;
        // The share sheet is a drawing of the system's own (as the photo grid of S05 is): its words keep the size
        // they are drawn at, so the 62-wide targets never break «Telegram» in two with large text.
        let drawn = Look {
            text_scale: 1.0,
            ..l
        };
        let target = |tile: AnyElement, label: &str| {
            // Up to 62 wide; on a narrow phone the four share the row (gap 4), so «WhatsApp» keeps its line.
            col()
                .items_center()
                .gap(px(4.))
                .flex_1()
                .min_w_0()
                .max_w(px(62.))
                .child(tile)
                .child(
                    // May reach 2 pt into the gap on each side: a name is never broken inside a word.
                    text(&drawn, CAPTION.sized(12., 15.), p.ink2, label.to_string())
                        .w_full()
                        .min_w(px(64.))
                        .text_center(),
                )
        };
        let plain = |bg, fg, ic: Ic, size: f32| {
            div()
                .size(px(48.))
                .rounded(px(R_MD))
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(ic, size, fg))
                .into_any_element()
        };
        let sheet = card(&l)
            .pt(px(14.))
            .px(px(14.))
            .pb(px(12.))
            .gap(px(12.))
            .child(
                row()
                    .gap(px(10.))
                    .child(art_photo("borscht", 56., R_MD))
                    .child(
                        col()
                            .child(text(&drawn, BODY_M, p.ink, t!("Поделиться", "Share")))
                            .child(text(
                                &drawn,
                                CAPTION,
                                p.ink3,
                                tf!(
                                    "{} · Галерея",
                                    "{} · Gallery",
                                    fmt::count(1, fmt::words::PHOTOS)
                                ),
                            )),
                    ),
            )
            .child(
                // Icons in one line when a name takes two («Stop Overeating»).
                row()
                    .items_start()
                    .justify_between()
                    .gap(px(4.))
                    .child(target(
                        plain(p.accent, p.accent_on, Ic::Utensils, 22.),
                        i18n::app_name(),
                    ))
                    .child(target(
                        brand_tile(Brand::Telegram, 48., R_MD).into_any_element(),
                        "Telegram",
                    ))
                    .child(target(
                        brand_tile(Brand::WhatsApp, 48., R_MD).into_any_element(),
                        "WhatsApp",
                    ))
                    .child(target(
                        plain(p.subtle, p.ink2, Ic::Ellipsis, 20.),
                        t!("Ещё", "More"),
                    )),
            );
        let ok = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.account
                .update(cx, |a, cx| a.set_auto_import(false, cx));
            this.next(cx)
        });
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(sheet)
            .child(text(&l, H1, p.ink, t!("Фото — через «Поделиться»", "Photos via Share")).mt(px(22.)))
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    t!(
                        "В версии из Google Play я не читаю галерею сам — так требуют правила магазина.",
                        "In the Google Play version I don't read the gallery myself: the store's rules say so."
                    ),
                )
                .mt(px(8.)),
            )
            .child(
                col()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(promise(
                        &l,
                        Ic::Camera,
                        t!(
                            "Сфотографируй в приложении — кнопка «+»",
                            "Take a photo in the app with the “+” button"
                        ),
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::Share2,
                        t!(
                            "Или поделись снимком из Галереи или Google Фото",
                            "Or share a shot from Gallery or Google Photos"
                        ),
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::Images,
                        t!(
                            "Несколько фото сразу соберу в один приём",
                            "Several photos at once become one meal"
                        ),
                        None,
                    )),
            );
        let foot = bottom(cx, 20., 40.)
            .child(
                Btn::new("photos-ok", BtnKind::Primary, BtnSize::L)
                    .label(t!("Понятно", "Got it"))
                    .block()
                    .mark("photos-ok")
                    .on_click(ok),
            )
            .child(note(&l, auto_version_note(hz_core::DEFAULT_SERVER)));
        (body, foot)
    }
}

impl Render for PhotosScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        match self.route.clone() {
            Route::PhotosLimited { denied } => {
                let top = self.top_bar(&l, false, cx);
                let (body, foot) = self.limited(denied, cx);
                screen_with("photos", &l, top, body, foot, cx)
            }
            Route::PhotosShare => {
                let top = self.top_bar(&l, true, cx);
                let (body, foot) = self.share(cx);
                screen_with("photos", &l, top, body, foot, cx)
            }
            _ => {
                let top = self.top_bar(&l, true, cx);
                let (body, foot) = self.auto(cx);
                screen_with("photos", &l, top, body, foot, cx)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::auto_version_note;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_auto_version_note_names_the_builds_own_server() {
        with_locale(Locale::Ru, russian);
        with_locale(Locale::En, || {
            assert_eq!(
                auto_version_note("https://food.example.org"),
                "The version from food.example.org finds food in the gallery by itself."
            );
            assert!(auto_version_note("").contains("outside Google Play"));
        });
    }

    fn russian() {
        assert_eq!(
            auto_version_note("https://food.example.org"),
            "Автопоиск в галерее есть в версии с сайта food.example.org."
        );
        assert_eq!(
            auto_version_note(""),
            "Автопоиск в галерее есть в версии приложения не из Google Play."
        );
    }
}
