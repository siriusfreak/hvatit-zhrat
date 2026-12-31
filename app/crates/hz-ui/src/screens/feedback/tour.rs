//! S48 · Тур — `/tour` (ADR-0006 §8): five full-screen cards, shown once per device
//! and [`hz_core::TOUR_VERSION`] after the onboarding (and to people who had done it before the tour existed),
//! and again from Settings «Показать тур снова».
//!
//! A card is a picture (`art/tour-*.svg`: the app's own plates, water and buttons, one drawing per theme), its
//! title (`H1`) and the app's voice (`BODY`). «Пропустить» (not on the last card), the step dots, «Дальше» and
//! «Понятно, к дневнику» on the last. The photos card follows the phone (the gallery is not searched: photos
//! through «+», with a pointer to Settings where that can change), the water card and the last one the server: no
//! containers — the plain buttons; no shake — no arcs; no reports — the support contact.

use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription,
    Window, div, img, px,
};

use super::store::FeedbackStore;
use crate::{
    components::{Btn, BtnKind, BtnSize, chrome::step_dots, col, row, text},
    design::{BODY, H1, look},
    marks,
    platform::insets,
    shell::{
        Env,
        routes::{Route, Tab},
    },
};

/// One card of the tour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card {
    Photos,
    /// Card 1′: the gallery is not searched (auto-import off or no photo access): «+», and Settings.
    PhotosManual,
    /// Card 1″: a build that never reads the gallery (Google Play): «+» only.
    PhotosPick,
    Fixes,
    Water,
    /// Card 3′: a server without containers.
    WaterPlain,
    Day,
    /// Card 5: shake it.
    Shake,
    /// Card 5′: no shake here, Settings.
    Report,
    /// Card 5″: a server without reports, the support contact.
    Contact,
}

/// What the cards depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Server {
    pub containers: bool,
    pub feedback: bool,
    pub shake: bool,
    /// The app looks for food in the gallery by itself: auto-import on and photo access given.
    pub auto_photos: bool,
    /// This build can do that at all (not the Play flavor).
    pub gallery: bool,
}

/// The five cards for this server and phone.
pub fn cards(s: Server) -> [Card; 5] {
    [
        match (s.auto_photos, s.gallery) {
            (true, _) => Card::Photos,
            (false, true) => Card::PhotosManual,
            (false, false) => Card::PhotosPick,
        },
        Card::Fixes,
        if s.containers {
            Card::Water
        } else {
            Card::WaterPlain
        },
        Card::Day,
        match (s.feedback, s.shake) {
            (false, _) => Card::Contact,
            (true, true) => Card::Shake,
            (true, false) => Card::Report,
        },
    ]
}

impl Card {
    pub fn art(self) -> &'static str {
        match self {
            Card::Photos | Card::PhotosManual | Card::PhotosPick => "photos",
            Card::Fixes => "fixes",
            Card::Water => "water",
            Card::WaterPlain => "water-plain",
            Card::Day => "day",
            Card::Shake => "shake",
            Card::Report => "sheet",
            Card::Contact => "mail",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Card::Photos => t!("Фото находятся сами", "Photos find themselves"),
            Card::PhotosManual | Card::PhotosPick => {
                t!("Сфотографируй — и готово", "Take a photo, that's it")
            }
            Card::Fixes => t!("Поправить — одним касанием", "Fix it in one tap"),
            Card::Water => t!("Вода и свои ёмкости", "Water and your own bottles"),
            Card::WaterPlain => t!("Вода — в одно касание", "Water in one tap"),
            Card::Day => t!("День и история", "Your day and its history"),
            Card::Shake => t!("Что-то не так — встряхни", "Something wrong? Shake it"),
            Card::Report | Card::Contact => {
                t!("Что-то не так — напиши", "Something wrong? Tell us")
            }
        }
    }

    pub fn body(self) -> &'static str {
        match self {
            Card::Photos => t!(
                "Снимай еду как обычно — я сам найду снимки в галерее, соберу их в приём и положу черновик во «Нашлось». Верно — смахни карточку вправо.",
                "Shoot your food as usual — I'll find the photos in your library, group them into a meal and put a draft in «Found». If it is right, swipe the card to the right."
            ),
            Card::PhotosManual => t!(
                "Нажми «+» и сфотографируй еду или выбери снимки из галереи — соберу приём и положу черновик во «Нашлось». Чтобы я находил их сам, включи в Настройках «Искать еду в галерее».",
                "Tap «+» and take a photo or pick some from your gallery — I'll make a meal of them and put a draft in «Found». To have me find them myself, turn on «Find food in the gallery» in Settings."
            ),
            Card::PhotosPick => t!(
                "Нажми «+» и сфотографируй еду или выбери снимки из галереи — соберу приём и положу черновик во «Нашлось». Верно — смахни карточку вправо.",
                "Tap «+» and take a photo or pick some from your gallery — I'll make a meal of them and put a draft in «Found». If it is right, swipe the card to the right."
            ),
            Card::Fixes => t!(
                "На карточке — кнопки вроде «Половина» или «Без соуса». Не то — скажи словами или голосом, а любую цифру поправь руками.",
                "On the card there are buttons like «Half» or «No sauce». Not quite right? Say it in words or by voice, or change any number by hand."
            ),
            Card::Water => t!(
                "Жми кнопку с водой на «Сегодня»: там твоя ёмкость, другие объёмы — под «+». Сфотографируй свою бутылку один раз — и на фото я её узнаю сам.",
                "Tap the water button on «Today»: it holds your own bottle, other amounts are under «+». Take one photo of your bottle, and I'll recognise it in photos too."
            ),
            Card::WaterPlain => t!(
                "Жми кнопку с водой на «Сегодня», другие объёмы — под «+». Вода из чая и супа посчитается сама.",
                "Tap the water button on «Today», other amounts are under «+». Water from tea and soup is counted by itself."
            ),
            Card::Day => t!(
                "На «Сегодня» — весь день по порядку: еда, вода, движение. Нажми на дату — откроется история и любой прошлый день.",
                "«Today» shows the whole day in order: food, water, movement. Tap the date to open the history and any past day."
            ),
            Card::Shake => t!(
                "Встряхни телефон или открой Настройки → «Сообщить о проблеме». Приложу снимок экрана и сведения о приложении — всё покажу до отправки.",
                "Shake your phone or open Settings → «Report a problem». I'll attach a screenshot and app details — and show you all of it before sending."
            ),
            Card::Report => t!(
                "Настройки → «Сообщить о проблеме»: приложу снимок экрана и сведения о приложении — всё покажу до отправки.",
                "Settings → «Report a problem»: I'll attach a screenshot and app details — and show you all of it before sending."
            ),
            Card::Contact => t!(
                "Контакт поддержки — в Настройках, внизу. Пара слов и снимок экрана помогут быстрее всего.",
                "The support contact is at the bottom of Settings. A few words and a screenshot help most."
            ),
        }
    }
}

/// The least of the picture: under it the words scroll.
const ART_MIN: f32 = 72.;

/// What the cards depend on, from the stores.
pub fn server_of(env: &Env, cx: &App) -> Server {
    let f = env.stores.feedback.read(cx);
    let a = env.stores.account.read(cx);
    let gallery = !a.device.play();
    let access = !matches!(
        a.device.photos,
        hz_core::platform::PhotoAccess::Denied | hz_core::platform::PhotoAccess::Restricted
    );
    Server {
        containers: env.stores.containers.read(cx).shown(),
        feedback: f.supported,
        shake: f.shake_active(),
        auto_photos: gallery && a.settings.auto_import && access,
        gallery,
    }
}

/// The tour over «Сегодня» when this device has not seen it, the person is in and no onboarding runs.
pub fn maybe_show(env: &Env, cx: &mut App) {
    let due = env.stores.feedback.read(cx).tour_due();
    let active = env.stores.account.read(cx).onboarding.active;
    let ready = env.stores.session.read(cx).gate == crate::stores::Gate::Ready;
    if !due || active || !ready {
        return;
    }
    if env.nav.read(cx).stack().last() == Some(&Route::Tour) {
        return;
    }
    log::info!("tour: shown (version {})", hz_core::TOUR_VERSION);
    env.stores.feedback.update(cx, |s, cx| s.tour_start(cx));
    env.nav.update(cx, |n, cx| {
        n.select(Tab::Today, cx);
        n.push(Route::Tour, cx);
    });
}

/// Settings «Показать тур снова»: from the first card, `tour_seen` left as it is.
pub fn replay(env: &Env, cx: &mut App) {
    env.stores.feedback.update(cx, |s, cx| s.tour_start(cx));
    env.nav.update(cx, |n, cx| n.push(Route::Tour, cx));
}

/// The tour ends: remembered, and back to where it was opened (or «Сегодня»).
fn finish(env: &Env, cx: &mut App) {
    env.stores.feedback.update(cx, |s, cx| s.tour_done(cx));
    env.nav.update(cx, |n, cx| {
        if n.stack().last() == Some(&Route::Tour) {
            n.back(cx);
        }
    });
}

/// The dots and the big button under a card, with the home area: a toast stands above them.
pub fn foot_height(bottom_inset: f32) -> f32 {
    12. + 8. + 16. + 56. + (bottom_inset + 6.).max(24.)
}

pub struct TourScreen {
    env: Env,
    store: Entity<FeedbackStore>,
    _subs: Vec<Subscription>,
}

impl TourScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.feedback.clone();
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.containers, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.account, |_, _, cx| cx.notify()),
            // The system's «Назад» (Android, the iOS edge swipe) leaves the tour too: it counts as skipped.
            cx.subscribe(
                &env.nav,
                |this, _, ev: &crate::shell::nav::Navigated, cx| {
                    if ev.from == Route::Tour && ev.to != Route::Tour {
                        this.store.update(cx, |s, cx| s.tour_done(cx));
                    }
                },
            ),
        ];
        Self {
            env,
            store,
            _subs: subs,
        }
    }
}

impl Render for TourScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let ins = insets(cx);
        let cards = cards(server_of(&self.env, cx));
        let i = self.store.read(cx).tour_card.min(cards.len() - 1);
        let card = cards[i];
        let last = i + 1 == cards.len();
        let vh = f32::from(window.viewport_size().height);
        let vw = f32::from(window.viewport_size().width).min(520.);
        // §8.3: the picture is min(42 % of the height, 300) and gives its height to the words, down to ART_MIN.
        let art_h = (vh * 0.42).min(300.);
        let art_w = (art_h * 1.2).min(vw - 48.);
        let art_h = art_w / 1.2;
        let theme = if p.dark { "dark" } else { "light" };
        let picture = img(format!("art/tour-{}-{theme}.svg", card.art()))
            .flex_shrink(1.)
            .min_h(px(ART_MIN))
            .w(px(art_w))
            .h(px(art_h))
            .object_fit(ObjectFit::Contain);
        let env = self.env.clone();
        let skip = (!last).then(|| {
            let env = env.clone();
            Btn::new("tour-skip", BtnKind::Tertiary, BtnSize::M)
                .label(t!("Пропустить", "Skip"))
                .mark("S48-skip")
                .on_click(move |_, _, cx| finish(&env, cx))
        });
        let next = {
            let env = env.clone();
            let store = self.store.clone();
            let (label, mark) = if last {
                (t!("Понятно, к дневнику", "Got it, to my diary"), "S48-done")
            } else {
                (t!("Дальше", "Next"), "S48-next")
            };
            Btn::new("tour-next", BtnKind::Primary, BtnSize::L)
                .label(label)
                .block()
                .mark(mark)
                .on_click(move |_, _, cx| {
                    if last {
                        finish(&env, cx);
                    } else {
                        store.update(cx, |s, cx| s.tour_go(i + 1, cx));
                    }
                })
        };
        let n = cards.len();
        let a11y = tf!(
            "Карточка {} из {n}. {}. {}",
            "Card {} of {n}. {}. {}",
            i + 1,
            card.title(),
            card.body()
        );
        let content = col()
            .id(gpui::ElementId::Name(format!("tour-card-{i}").into()))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .items_center()
            .px(px(28.))
            .gap(px(16.))
            .role(Role::Group)
            .aria_label(a11y)
            .child(div().flex_none().h(px((vh * 0.04).clamp(8., 32.))))
            .child(picture)
            .child(
                col()
                    .flex_none()
                    .w_full()
                    .max_w(px(420.))
                    .gap(px(10.))
                    .child(text(&l, H1, p.ink, card.title()))
                    .child(text(&l, BODY, p.ink2, card.body())),
            );
        let back = (i > 0).then(|| {
            let store = self.store.clone();
            Btn::new("tour-back", BtnKind::Tertiary, BtnSize::M)
                .label(t!("Назад", "Back"))
                .mark("S48-back")
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.tour_go(i - 1, cx)))
        });
        let top = row()
            .flex_none()
            .h(px(44.))
            .px(px(8.))
            .justify_between()
            .child(div().children(back))
            .child(div().children(skip));
        let foot = col()
            .flex_none()
            .gap(px(16.))
            .px(px(20.))
            .pt(px(12.))
            .pb(px((ins.bottom + 6.).max(24.)))
            .child(row().justify_center().child(step_dots(&l, i + 1, n)))
            .child(next);
        div()
            .id("tour")
            .relative()
            .size_full()
            .bg(p.bg)
            .child(
                col()
                    .absolute()
                    .inset_0()
                    .pt(px(ins.top))
                    .child(top)
                    .child(content)
                    .child(foot),
            )
            .child(marks::mark(format!("S48-card-{}", i + 1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cards_follow_the_server_and_the_phone() {
        let all = Server {
            containers: true,
            feedback: true,
            shake: true,
            auto_photos: true,
            gallery: true,
        };
        assert_eq!(cards(all)[0], Card::Photos);
        assert_eq!(cards(all)[2], Card::Water);
        assert_eq!(cards(all)[4], Card::Shake);
        let old = Server::default();
        assert_eq!(cards(old)[2], Card::WaterPlain);
        assert_eq!(cards(old)[4], Card::Contact);
        let no_shake = Server {
            shake: false,
            ..all
        };
        assert_eq!(cards(no_shake)[4], Card::Report);
        // Auto-import off or no photo access (S05/S06 declined): no promise that photos find themselves.
        let manual = Server {
            auto_photos: false,
            ..all
        };
        assert_eq!(cards(manual)[0], Card::PhotosManual);
        assert_eq!(
            cards(old)[0],
            Card::PhotosPick,
            "the Play flavor never reads the gallery"
        );
    }

    #[test]
    fn every_card_has_its_picture_and_both_languages() {
        use gpui::AssetSource as _;
        let every = [
            Card::Photos,
            Card::PhotosManual,
            Card::PhotosPick,
            Card::Fixes,
            Card::Water,
            Card::WaterPlain,
            Card::Day,
            Card::Shake,
            Card::Report,
            Card::Contact,
        ];
        for c in every {
            for layer in ["light", "dark"] {
                let path = format!("art/tour-{}-{layer}.svg", c.art());
                assert!(crate::Assets.load(&path).unwrap().is_some(), "{path}");
            }
            for l in [hz_core::i18n::Locale::Ru, hz_core::i18n::Locale::En] {
                hz_core::i18n::with_locale(l, || {
                    assert!(!c.title().is_empty() && c.body().len() > 40);
                });
            }
        }
    }
}
