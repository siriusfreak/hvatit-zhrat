//! S05 · Фото: автопоиск, S06 · только выбранные / нет доступа, S07 · через «Поделиться» (the Android `play`
//! flavor) (DESIGN.md §10, step 3 of the onboarding).
//!
//! S05: what leaves the phone, drawn (food, receipts and scales go to the server with a check; the cat, the sunset,
//! the screenshot and the document stay, dimmed under a lock), the three promises, the iOS hint about «Полный
//! доступ», «Разрешить доступ к фото» (`photos.request`) or «Добавлять фото вручную». A limited or denied answer
//! leads to S06: why the scan cannot work and the two ways out (Settings, or manually). S07 asks for nothing: the
//! Play build reads no gallery, photos come through the camera and «Поделиться».

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use hz_core::platform::PhotoAccess;

use crate::{
    components::{Btn, BtnKind, BtnSize, col, row, surface::card, text},
    design::{BODY, BODY_M, CAPTION, H1, Look, look},
    fmt::{self, forms},
    icons::{Ic, icon, icon_w},
    screens::{
        onboarding::{
            flow,
            kit::{
                self, Brand, SRow, art_photo, bottom, brand_tile, centred, dots, note, promise,
                rows, screen, top,
            },
        },
        settings::account::{AccountEvent, AccountStore, Busy, Os, Step},
    },
    shell::{Env, routes::Route},
};

/// «снимок / снимка / снимков».
const SHOTS: fmt::Forms = forms("снимок", "снимка", "снимков");

/// S07's note: where the version that finds food in the gallery by itself comes from. A build with its own server
/// (`HZ_SERVER`) names that server's site; a build without one cannot know it.
fn auto_version_note(server: &str) -> String {
    match hz_core::server::ServerAddr::parse(server) {
        Ok(addr) => format!("Автопоиск в галерее есть в версии с сайта {}.", addr.host()),
        Err(_) => "Автопоиск в галерее есть в версии приложения не из Google Play.".into(),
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
                .child(art_photo(name, size, 12.)),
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
        .rounded(px(12.))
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
    _subs: Vec<Subscription>,
}

impl PhotosScreen {
    pub fn new(env: Env, route: Route, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if let AccountEvent::PhotosAnswered(access) = ev
                    && this.route == Route::PhotosAuto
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
        Self {
            env,
            account,
            route,
            _subs: subs,
        }
    }

    /// The step is behind: the onboarding goes on, or Settings gets its screen back.
    fn next(&mut self, cx: &mut Context<Self>) {
        if flow::onboarding(&self.env, cx) {
            flow::advance(&self.env, Step::Photos, cx);
        } else {
            self.env.nav.update(cx, |n, cx| {
                n.back(cx);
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

    fn auto(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let l = look(cx);
        let p = l.p;
        let (busy, ios) = {
            let a = self.account.read(cx);
            (a.is_busy(Busy::Photos), a.device.os == Os::Ios)
        };
        let grid = row()
            .flex_wrap()
            .justify_center()
            .gap(px(8.))
            .children(GRID.iter().map(|(n, f)| grid_tile(&l, n, *f, 80.)));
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
                    .child(text(&l, CAPTION, p.ink3, "еда, чеки, весы — на сервер")),
            )
            .child(
                row()
                    .gap(px(4.))
                    .child(icon(Ic::Lock, 14., p.ink3))
                    .child(text(&l, CAPTION, p.ink3, "остальное — здесь")),
            );
        let hint = ios.then(|| {
            row()
                .items_start()
                .gap(px(8.))
                .mt(px(12.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(p.subtle)
                .child(div().pt(px(1.)).child(icon(Ic::Info, 16., p.ink2)))
                .child(
                    text(
                        &l,
                        CAPTION,
                        p.ink2,
                        "В окне iOS выбери «Разрешить полный доступ»: с «выбранными фото» новые снимки не найдутся.",
                    )
                    .flex_1(),
                )
        });
        let account = self.account.clone();
        let manual = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.manually(cx));
        col()
            .flex_1()
            .px(px(20.))
            .pt(px(4.))
            .child(grid)
            .child(legend)
            .child(text(&l, H1, p.ink, "Еду в галерее найду сам").mt(px(14.)))
            .child(
                col()
                    .gap(px(10.))
                    .mt(px(12.))
                    .child(promise(
                        &l,
                        Ic::ScanEye,
                        "Смотрю фото на телефоне, без интернета",
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::CheckCheck,
                        "Записываешь ты: каждый приём ждёт твоего «Подтвердить»",
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::Calendar,
                        "Начинаю с сегодняшних снимков, старые не трогаю",
                        None,
                    )),
            )
            .children(hint)
            .child(
                bottom(cx, 20., 40.)
                    .child(
                        Btn::new("photos-allow", BtnKind::Primary, BtnSize::L)
                            .label("Разрешить доступ к фото")
                            .block()
                            .busy(busy)
                            .mark("photos-allow")
                            .on_click(move |_, _, cx| {
                                account.update(cx, |a, cx| a.request_photos(cx))
                            }),
                    )
                    .child(centred(
                        Btn::new("photos-manual", BtnKind::Tertiary, BtnSize::M)
                            .label("Добавлять фото вручную")
                            .mark("photos-manual")
                            .on_click(manual),
                    )),
            )
    }

    fn limited(&mut self, denied: bool, cx: &mut Context<Self>) -> gpui::Div {
        let l = look(cx);
        let p = l.p;
        let visible = self.account.read(cx).device.photos_visible;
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
                "Доступа к фото нет",
                "Галерея закрыта для приложения — новые фото еды искать негде.".to_string(),
            )
        } else {
            (
                "Видно только выбранные фото",
                format!(
                    "Ты открыл {}. Новые фото еды туда не попадут — искать их будет негде.",
                    fmt::count(visible.max(1) as i64, SHOTS)
                ),
            )
        };
        let account = self.account.clone();
        let mut group = vec![
            SRow::new("photos-settings", "Открыть настройки")
                .icon(Ic::Settings)
                .subtitle("Фото, затем «Полный доступ»")
                .chevron()
                .mark("photos-settings")
                .on_click(move |_, _, cx| account.update(cx, |a, cx| a.open_system_settings(cx))),
        ];
        if !denied {
            let account = self.account.clone();
            group.push(
                SRow::new("photos-more", "Выбрать ещё фото")
                    .icon(Ic::Images)
                    .subtitle("поможет только с теми, что уже сняты")
                    .chevron()
                    .mark("photos-more")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.manage_limited(cx))),
            );
        }
        let account = self.account.clone();
        let manual = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.manually(cx));
        col()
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
                    "Совсем без доступа тоже можно: камера, «Из галереи» и «Поделиться» работают и так, просто без автопоиска.",
                )
                .mt(px(14.)),
            )
            .child(
                bottom(cx, 20., 40.)
                    .child(
                        Btn::new("photos-open-settings", BtnKind::Primary, BtnSize::L)
                            .label("Открыть настройки")
                            .block()
                            .mark("photos-open-settings")
                            .on_click(move |_, _, cx| {
                                account.update(cx, |a, cx| a.open_system_settings(cx))
                            }),
                    )
                    .child(centred(
                        Btn::new("photos-continue", BtnKind::Tertiary, BtnSize::M)
                            .label("Продолжить вручную")
                            .mark("photos-continue")
                            .on_click(manual),
                    )),
            )
    }

    fn share(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let l = look(cx);
        let p = l.p;
        // The share sheet is a drawing of the system's own (as the photo grid of S05 is): its words keep the size
        // they are drawn at, so the 62-wide targets never break «Telegram» in two with large text.
        let drawn = Look {
            text_scale: 1.0,
            ..l
        };
        let target = |tile: AnyElement, label: &str| {
            col()
                .items_center()
                .gap(px(4.))
                .w(px(62.))
                .child(tile)
                .child(
                    text(&drawn, CAPTION.sized(12., 15.), p.ink2, label.to_string())
                        .w_full()
                        .text_center(),
                )
        };
        let plain = |bg, fg, ic: Ic, size: f32| {
            div()
                .size(px(48.))
                .rounded(px(14.))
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
                    .child(art_photo("borscht", 56., 10.))
                    .child(
                        col()
                            .child(text(&drawn, BODY_M, p.ink, "Поделиться"))
                            .child(text(
                                &drawn,
                                CAPTION,
                                p.ink3,
                                format!("{} · Галерея", fmt::count(1, fmt::words::PHOTOS)),
                            )),
                    ),
            )
            .child(
                row()
                    .justify_between()
                    .gap(px(14.))
                    .child(target(
                        plain(p.accent, p.accent_on, Ic::Utensils, 22.),
                        "Хватит жрать",
                    ))
                    .child(target(
                        brand_tile(Brand::Telegram, 48., 14.).into_any_element(),
                        "Telegram",
                    ))
                    .child(target(
                        brand_tile(Brand::WhatsApp, 48., 14.).into_any_element(),
                        "WhatsApp",
                    ))
                    .child(target(plain(p.subtle, p.ink2, Ic::Ellipsis, 20.), "Ещё")),
            );
        let ok = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.account
                .update(cx, |a, cx| a.set_auto_import(false, cx));
            this.next(cx)
        });
        col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(sheet)
            .child(text(&l, H1, p.ink, "Фото — через «Поделиться»").mt(px(22.)))
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    "В версии из Google Play я не читаю галерею сам — так требуют правила магазина.",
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
                        "Сфотографируй в приложении — кнопка «+»",
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::Share2,
                        "Или поделись снимком из Галереи или Google Фото",
                        None,
                    ))
                    .child(promise(
                        &l,
                        Ic::Images,
                        "Несколько фото сразу соберу в один приём",
                        None,
                    )),
            )
            .child(
                bottom(cx, 20., 40.)
                    .child(
                        Btn::new("photos-ok", BtnKind::Primary, BtnSize::L)
                            .label("Понятно")
                            .block()
                            .mark("photos-ok")
                            .on_click(ok),
                    )
                    .child(note(&l, auto_version_note(hz_core::DEFAULT_SERVER))),
            )
    }
}

impl Render for PhotosScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        match self.route.clone() {
            Route::PhotosLimited { denied } => {
                let top = self.top_bar(&l, false, cx);
                let body = self.limited(denied, cx);
                screen("photos", &l, top, body, cx)
            }
            Route::PhotosShare => {
                let top = self.top_bar(&l, true, cx);
                let body = self.share(cx);
                screen("photos", &l, top, body, cx)
            }
            _ => {
                let top = self.top_bar(&l, true, cx);
                let body = self.auto(cx);
                screen("photos", &l, top, body, cx)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::auto_version_note;

    #[test]
    fn the_auto_version_note_names_the_builds_own_server() {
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
