//! The component sheet: every component of DESIGN.md §9 in its states on a few long pages (boards 02 and 03),
//! with the mock data. The desktop gallery renders the pages next to the screens (`C1`…`C4`); developers open
//! them to see a component they change in all its states at once.

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use hz_core::platform::KeyboardKind;

use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        button::{add_key, icon_button},
        charts::{calories_chart, calories_legend, weight_chart},
        chips::{
            Confidence, TagKind, answer_chip, confidence, option_chip, refinement_chip, tag,
            voice_chip,
        },
        col,
        controls::{segmented, stepper, toggle},
        draft::{DayDraftRow, OnDraft, draft_card},
        field::{Composer, FieldNote, TextField, normalize_key},
        meters::{WaterStrip, bank_day, macro_row, movement_row},
        overlay::{dialog, toast},
        plate::{PlateView, SHEET, TODAY, mini_ring},
        row,
        surface::{BannerKind, banner, card, empty_state, group, section},
        text,
        thread::{ai_bubble, footnote, my_bubble},
    },
    design::{CAPTION, H2, H3, Look, look},
    fmt,
    icons::Ic,
    mock,
    model::{
        day::{DayDraft, Key, MacroKind, MacroMeter, Pick, Plate, Slice, SliceKind},
        draft::{Draft, Item, Status},
    },
};

/// The pages of the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Buttons, chips, tags, toggles, segmented, stepper, radio rows, fields, the composer.
    Controls,
    /// The plate in every state, meters, water and movement, the bank bar, rows, toasts, banners, empty state.
    Day,
    /// The draft card in every status, the day's draft rows, the correction thread.
    Drafts,
    /// The calories and weight charts with the table twin, a dialog.
    Charts,
    /// The plate of «Сегодня» at its own size in the states a day can bring, picks included.
    Plates,
}

impl Page {
    pub const ALL: [Page; 5] = [
        Page::Controls,
        Page::Day,
        Page::Drafts,
        Page::Charts,
        Page::Plates,
    ];

    /// «C1».
    pub fn code(self) -> &'static str {
        match self {
            Page::Controls => "C1",
            Page::Day => "C2",
            Page::Drafts => "C3",
            Page::Charts => "C4",
            Page::Plates => "C5",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Page::Controls => "controls",
            Page::Day => "day",
            Page::Drafts => "drafts",
            Page::Charts => "charts",
            Page::Plates => "plates",
        }
    }

    /// The height of the page in a 390-wide window.
    pub fn height(self) -> f32 {
        match self {
            Page::Controls => 1700.,
            Page::Day => 1900.,
            Page::Drafts => 4120.,
            Page::Charts => 1250.,
            Page::Plates => 5200.,
        }
    }

    pub fn parse(s: &str) -> Option<Page> {
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.code().eq_ignore_ascii_case(s.trim()))
    }
}

/// A window root showing `page` (wrapped in gpui-component's `Root` for the inputs).
pub fn root(page: Page, window: &mut Window, cx: &mut gpui::App) -> Entity<gpui_component::Root> {
    let view = cx.new(|cx| Specimens::new(page, window, cx));
    cx.new(|cx| gpui_component::Root::new(view, window, cx))
}

pub struct Specimens {
    page: Page,
    key: Entity<TextField>,
    key_error: Entity<TextField>,
    weight: Entity<TextField>,
    composer: Entity<Composer>,
    recording: Entity<Composer>,
}

impl Specimens {
    pub fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = cx.new(|cx| TextField::new("XXXX-XXXX", KeyboardKind::Default, window, cx));
        let key_error = cx.new(|cx| {
            let mut f =
                TextField::new("XXXX-XXXX", KeyboardKind::Default, window, cx);
            f.set_value(&normalize_key("7k3mq9px"), window, cx);
            f.set_note(
                FieldNote::Error(
                    t!(
                        "Ключ устарел: он живёт 15 минут. Попроси новый — /app в боте.",
                        "The key has expired: it lasts 15 minutes. Get a new one with /app in the bot."
                    )
                    .into(),
                ),
                cx,
            );
            f
        });
        let weight = cx.new(|cx| {
            let mut f = TextField::new("", KeyboardKind::Decimal, window, cx)
                .with_unit(fmt::units::kg())
                .with_height(52.);
            f.set_value("84", window, cx);
            f
        });
        let composer =
            cx.new(|cx| Composer::new(t!("Поправить словами…", "Fix it in words…"), window, cx));
        let recording = cx.new(|cx| {
            let mut c = Composer::new(t!("Поправить словами…", "Fix it in words…"), window, cx);
            c.set_recording(
                Some((
                    4,
                    vec![0.3, 0.7, 0.5, 0.9, 0.6, 0.8, 0.4, 0.7, 0.3, 0.5, 0.2],
                )),
                cx,
            );
            c
        });
        Self {
            page,
            key,
            key_error,
            weight,
            composer,
            recording,
        }
    }
}

fn panel(l: &Look, title: &str, body: impl IntoElement) -> gpui::Div {
    col()
        .gap(px(10.))
        .child(text(l, H3, l.p.ink, title.to_string()))
        .child(body)
}

fn noop() -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    |_, _, _| {}
}

fn controls(this: &Specimens, l: &Look, window: &Window) -> gpui::Div {
    let buttons = col()
        .gap(px(10.))
        .child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Btn::new("b-primary", BtnKind::Primary, BtnSize::S)
                        .label(t!("Записать", "Log"))
                        .icon(Ic::Check),
                )
                .child(
                    Btn::new("b-pressed", BtnKind::Primary, BtnSize::S)
                        .label(t!("Нажата", "Pressed"))
                        .pressed(true),
                )
                .child(
                    Btn::new("b-disabled", BtnKind::Primary, BtnSize::S)
                        .label(t!("Недоступна", "Unavailable"))
                        .disabled(true),
                )
                .child(
                    Btn::new("b-busy", BtnKind::Primary, BtnSize::S)
                        .label(t!("Ждём", "Waiting"))
                        .busy(true),
                ),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Btn::new("b-second", BtnKind::Secondary, BtnSize::S)
                        .label(t!("Поправить", "Fix")),
                )
                .child(
                    Btn::new("b-tint", BtnKind::Tint, BtnSize::S)
                        .label(t!("Вставить", "Paste"))
                        .icon(Ic::ClipboardPaste),
                )
                .child(
                    Btn::new("b-tert", BtnKind::Tertiary, BtnSize::S)
                        .label(t!("Не еда", "Not food")),
                ),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Btn::new("b-danger", BtnKind::DangerOutline, BtnSize::S)
                        .label(t!("Удалить чек", "Delete receipt")),
                )
                .child(
                    Btn::new("b-dtext", BtnKind::DangerText, BtnSize::S)
                        .label(t!("Удалить", "Delete")),
                )
                .child(
                    Btn::new("b-water", BtnKind::Water, BtnSize::S)
                        .label(format!("+{}", fmt::ml(250)))
                        .icon(Ic::Plus),
                ),
        )
        .child(
            row()
                .gap(px(8.))
                .child(icon_button(
                    l,
                    "ib-mic",
                    Ic::Mic,
                    true,
                    t!("Голосом", "By voice"),
                    noop(),
                ))
                .child(icon_button(
                    l,
                    "ib-more",
                    Ic::Ellipsis,
                    false,
                    t!("Ещё", "More"),
                    noop(),
                ))
                .child(add_key(l, noop())),
        )
        .child(
            Btn::new("b-large", BtnKind::Primary, BtnSize::L)
                .label(t!("Войти", "Sign in"))
                .icon(Ic::LogIn)
                .block(),
        )
        .child(
            Btn::new("b-dock", BtnKind::Primary, BtnSize::Dock)
                .label(tf!(
                    "Записать все · 2 · {}",
                    "Log all · 2 · {}",
                    format!("≈\u{00A0}{}", fmt::kcal(983.))
                ))
                .icon(Ic::CheckCheck)
                .block(),
        );
    let chips = col()
        .gap(px(10.))
        .child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .child(answer_chip(
                    l,
                    "c-oil",
                    t!("На масле", "Pan-fried"),
                    true,
                    noop(),
                ))
                .child(answer_chip(
                    l,
                    "c-oven",
                    t!("В духовке", "Baked"),
                    false,
                    noop(),
                ))
                .child(voice_chip(l, "c-voice", noop()))
                .child(refinement_chip(
                    l,
                    "c-more",
                    t!("Порция 300 г", "Portion 300 g"),
                    crate::components::chips::ChipKind::Instant(Some("+90".into())),
                    noop(),
                ))
                .child(refinement_chip(
                    l,
                    "c-ask",
                    t!("без сметаны", "no sour cream"),
                    crate::components::chips::ChipKind::Ai,
                    noop(),
                )),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .child(confidence(l, Confidence::High))
                .child(confidence(l, Confidence::Medium))
                .child(confidence(l, Confidence::Low))
                .child(tag(
                    l,
                    TagKind::Warn,
                    Some(Ic::CircleQuestionMark),
                    t!("нужен ответ", "needs an answer"),
                ))
                .child(tag(
                    l,
                    TagKind::Accent,
                    Some(Ic::Sparkles),
                    t!("ИИ пересчитал", "AI recounted"),
                )),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .child(tag(
                    l,
                    TagKind::Good,
                    Some(Ic::Check),
                    t!("в норме", "within target"),
                ))
                .child(tag(
                    l,
                    TagKind::Warn,
                    Some(Ic::TriangleAlert),
                    t!("маловато", "a bit low"),
                ))
                .child(tag(
                    l,
                    TagKind::Bad,
                    Some(Ic::TriangleAlert),
                    tf!("перебор {}", "{} over", 160),
                ))
                .child(tag(
                    l,
                    TagKind::Warn,
                    Some(Ic::PiggyBank),
                    tf!("банк {}", "bank {}", fmt::signed(-128)),
                ))
                .child(tag(
                    l,
                    TagKind::Water,
                    Some(Ic::GlassWater),
                    fmt::liters(1250),
                ))
                .child(tag(
                    l,
                    TagKind::Plain,
                    None,
                    t!("в калории не идёт", "not counted in calories"),
                )),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(10.))
                .child(toggle(l, "t-on", t!("Включено", "On"), true, false, noop()))
                .child(toggle(
                    l,
                    "t-off",
                    t!("Выключено", "Off"),
                    false,
                    false,
                    noop(),
                ))
                .child(toggle(
                    l,
                    "t-dis",
                    t!("Недоступно", "Unavailable"),
                    true,
                    true,
                    noop(),
                ))
                .child(div().flex_1().child(segmented(
                    l,
                    "period",
                    &[
                        t!("Неделя", "Week"),
                        t!("Месяц", "Month"),
                        t!("Год", "Year"),
                    ],
                    1,
                    |_, _, _| {},
                ))),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(option_chip(
                    l,
                    "o-3",
                    &fmt::count(3, fmt::words::DAYS),
                    &fmt::signed(-176),
                    false,
                    noop(),
                ))
                .child(option_chip(
                    l,
                    "o-5",
                    &fmt::count(5, fmt::words::DAYS),
                    &fmt::signed(-106),
                    true,
                    noop(),
                ))
                .child(option_chip(
                    l,
                    "o-7",
                    &fmt::count(7, fmt::words::DAYS),
                    &fmt::signed(-75),
                    false,
                    noop(),
                )),
        )
        .child(stepper(
            l,
            "grams",
            "100",
            t!("грамм", "grams"),
            noop(),
            noop(),
        ));
    let fields = col()
        .gap(px(10.))
        .child(this.key.clone())
        .child(this.key_error.clone())
        .child(this.weight.clone())
        .child(this.composer.clone())
        .child(this.recording.clone());
    col()
        .gap(px(24.))
        .child(panel(l, t!("Кнопки", "Buttons"), buttons))
        .child(panel(
            l,
            t!("Чипы, метки, переключатели", "Chips, tags, switches"),
            chips,
        ))
        .child(panel(
            l,
            t!("Поля и поправка", "Fields and correction"),
            fields,
        ))
        .child(panel(
            l,
            t!("Фото и движение", "Photos and motion"),
            col()
                .gap(px(14.))
                .child(
                    row()
                        .gap(px(16.))
                        .px(px(5.))
                        .py(px(5.))
                        .child(crate::photo::PhotoTile::round("mock:borscht", 48.))
                        .child(crate::photo::PhotoTile::round("mock:oatmeal", 64.))
                        .child(crate::photo::PhotoTile::round("", 48.))
                        .child(crate::components::chrome::avatar(l, "А", 44.)),
                )
                .child(crate::motion::specimen(l, window)),
        ))
}

fn day(l: &Look) -> gpui::Div {
    let plates = [
        Plate {
            base: 2100,
            effective: 1972,
            eaten: 1067,
        },
        Plate {
            base: 2100,
            effective: 1972,
            eaten: 2030,
        },
        Plate {
            base: 2100,
            effective: 1972,
            eaten: 2340,
        },
        Plate {
            base: 2100,
            effective: 2100,
            eaten: 0,
        },
        Plate {
            base: 2100,
            effective: 2240,
            eaten: 1200,
        },
        Plate {
            base: 0,
            effective: 0,
            eaten: 0,
        },
    ];
    let plate_grid =
        row()
            .flex_wrap()
            .gap(px(16.))
            .justify_center()
            .children(plates.iter().enumerate().map(|(i, pl)| {
                div().py(px(14.)).child(
                    PlateView::new(
                        gpui::ElementId::Name(format!("plate-{i}").into()),
                        *pl,
                        SHEET,
                        String::new(),
                    )
                    .set_targets(Box::new(|_, _, _| {})),
                )
            }));
    let pace = 400. / 900.;
    let meters = vec![
        MacroMeter::new(MacroKind::Protein, 66., 151., pace),
        MacroMeter::new(MacroKind::Fiber, 8., 29., pace),
        MacroMeter::new(MacroKind::Fat, 68., 63., pace),
        MacroMeter::new(MacroKind::Carbs, 290., 232., pace),
    ];
    let today = mock::today();
    let rings = row().gap(px(10.)).children(
        [
            (
                Plate {
                    base: 2100,
                    effective: 2100,
                    eaten: 1900,
                },
                false,
            ),
            (
                Plate {
                    base: 2100,
                    effective: 2100,
                    eaten: 2250,
                },
                false,
            ),
            (
                Plate {
                    base: 2100,
                    effective: 2100,
                    eaten: 2700,
                },
                false,
            ),
            (
                Plate {
                    base: 2100,
                    effective: 2100,
                    eaten: 820,
                },
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (pl, partial))| {
            mini_ring(
                l,
                pl,
                partial,
                text(l, CAPTION.sized(12., 14.), l.p.ink2, (21 + i).to_string()),
            )
        }),
    );
    let bank = group(l)
        .child(bank_day(
            l,
            t!("сегодня", "today"),
            text(
                l,
                CAPTION,
                l.p.ink2,
                tf!(
                    "{} {} прогулка = {}",
                    "{} {} walk = {}",
                    fmt::signed(-200),
                    fmt::signed(72),
                    fmt::int(1972)
                ),
            ),
            2100,
            1972,
            tf!(
                "Сегодня: норма {}, банк минус 128",
                "Today: target {}, bank minus 128",
                fmt::int(1972)
            ),
        ))
        .child(div().border_t_1().border_color(l.p.line).child(bank_day(
            l,
            t!("вс, 27 дек", "Sun, Dec 27"),
            text(
                l,
                CAPTION,
                l.p.ink2,
                format!("{} = {}", fmt::signed(-200), fmt::int(1900)),
            ),
            2100,
            1900,
            tf!(
                "Воскресенье, 27 декабря: норма {}, банк минус 200",
                "Sunday, December 27: target {}, bank minus 200",
                fmt::int(1900)
            ),
        )));
    let toasts = col()
        .gap(px(8.))
        .child(toast(
            l,
            Ic::Check,
            tf!(
                "Записал {} · {}",
                "Logged {} · {}",
                fmt::count(2, fmt::words::MEALS),
                fmt::kcal(983.)
            ),
            Some((t!("Отменить", "Undo").into(), Box::new(|_, _, _| {}))),
            Some((
                "t1".into(),
                crate::design::UNDO_ALL,
                std::time::Instant::now(),
            )),
        ))
        .child(toast(
            l,
            Ic::TriangleAlert,
            t!("Записал 2 · 1 не вышло", "Logged 2 · 1 failed"),
            Some((t!("Повторить", "Retry").into(), Box::new(|_, _, _| {}))),
            None,
        ))
        .child(toast(
            l,
            Ic::WifiOff,
            t!(
                "Нет связи — фото подождут и уйдут сами",
                "Offline — photos will upload once you're back online"
            ),
            None,
            None,
        ));
    let banners = col()
        .gap(px(8.))
        .child(banner(
            l,
            "bn-1",
            BannerKind::Quiet,
            Ic::WifiOff,
            None,
            &tf!(
                "Нет связи — показываю сохранённое в {}. Фото уйдут сами.",
                "Offline — showing what was saved at {}. Photos will upload once you're back online.",
                hz_core::format::clock(13, 40)
            ),
            None,
        ))
        .child(banner(
            l,
            "bn-2",
            BannerKind::Error,
            Ic::ChefHat,
            None,
            t!(
                "Повар задумался: сервер не ответил. Фото целы.",
                "The cook is thinking: the server didn't answer. Photos are safe."
            ),
            Some((t!("Повторить", "Retry"), Box::new(|_, _, _| {}))),
        ))
        .child(banner(
            l,
            "bn-3",
            BannerKind::Attention,
            Ic::ScanEye,
            Some(t!("ИИ не видит фото", "AI can't see photos")),
            t!(
                "Нет согласия: снимки ждут на телефоне и не уходят.",
                "No consent yet: photos stay on your phone."
            ),
            Some((t!("Согласиться", "Agree"), Box::new(|_, _, _| {}))),
        ))
        .child(banner(
            l,
            "bn-4",
            BannerKind::Water,
            Ic::HeartPulse,
            Some(t!("Нужен Health Connect", "Health Connect needed")),
            t!(
                "На этом Android его нет или он устарел.",
                "It's missing or outdated on this phone."
            ),
            Some((t!("Установить", "Install"), Box::new(|_, _, _| {}))),
        ));
    let empty = card(l).child(empty_state(
        l,
        Ic::ChartColumn,
        110.,
        t!(
            "Пока нет ни одного законченного дня",
            "No finished days yet"
        ),
        t!(
            "Первый столбец появится завтра утром.",
            "The first bar shows up tomorrow morning."
        ),
        None,
    ));
    col()
        .gap(px(24.))
        .child(panel(
            l,
            t!("Тарелка · состояния", "Plate · states"),
            plate_grid,
        ))
        .child(panel(
            l,
            t!("Мини-тарелки календаря", "Calendar mini plates"),
            rings,
        ))
        .child(panel(
            l,
            t!("Шкалы БЖУ", "Macro meters"),
            col().gap(px(10.)).child(macro_row(l, &meters)),
        ))
        .child(panel(
            l,
            t!("Вода и движение", "Water and movement"),
            col()
                .gap(px(10.))
                .child(WaterStrip::new(today.water, 250, String::new(), noop()))
                .children(today.movement.as_ref().map(|m| movement_row(l, m))),
        ))
        .child(panel(l, t!("Банк по дням", "Bank by day"), bank))
        .child(panel(l, t!("Тосты", "Toasts"), toasts))
        .child(panel(
            l,
            t!("Баннеры и пустое", "Banners and empty state"),
            col().gap(px(10.)).child(banners).child(empty),
        ))
}

/// The plate at the size of «Сегодня»: what the ring does with many meals, no photos, too much food, no norm.
fn plates(l: &Look) -> gpui::Div {
    use SliceKind::{Draft as D, Meal as M};
    const PHOTOS: [&str; 4] = [
        "mock:syrniki",
        "mock:cappuccino",
        "mock:borscht",
        "mock:eclair",
    ];
    let share = |i: usize, (kind, kcal, photo): (SliceKind, i64, bool)| {
        let key = match kind {
            M => Key::Meal(i as i64),
            D => Key::Draft(i as i64),
        };
        Slice {
            key,
            kind,
            kcal,
            approximate: kind == D,
            title: t!("Борщ, бутерброд с сельдью", "Borscht, herring sandwich").into(),
            sub: t!("13:05, обед", "13:05, lunch").into(),
            photo: photo.then(|| PHOTOS[i % PHOTOS.len()].into()),
            open: Some(key),
        }
    };
    type Shares = Vec<(SliceKind, i64, bool)>;
    let many = [220, 15, 5, 180, 90, 10, 130, 45, 210, 60, 240, 20];
    let states: Vec<(&str, i64, i64, Shares, Option<Pick>)> = vec![
        (
            t!(
                "Двенадцать приёмов, есть крошечные",
                "Twelve meals, some tiny"
            ),
            2100,
            1972,
            many.iter().map(|k| (M, *k, *k > 15)).collect(),
            None,
        ),
        (
            t!("Без фото", "No photos"),
            2100,
            2100,
            vec![(M, 430, false), (M, 610, false), (M, 95, false)],
            None,
        ),
        (
            t!("Выбран приём", "A meal is picked"),
            2100,
            1972,
            vec![
                (M, 430, true),
                (M, 120, true),
                (M, 517, true),
                (D, 290, true),
            ],
            Some(Pick::Slice(Key::Meal(2))),
        ),
        (
            t!("Выбран черновик", "A draft is picked"),
            2100,
            1972,
            vec![
                (M, 430, true),
                (M, 120, true),
                (M, 517, true),
                (D, 290, true),
            ],
            Some(Pick::Slice(Key::Draft(3))),
        ),
        (
            t!("Выбран банк", "The bank is picked"),
            2100,
            1972,
            vec![(M, 430, true), (M, 120, true), (M, 517, true)],
            Some(Pick::Bank),
        ),
        (
            t!("Банк добавляет", "The bank gives"),
            2100,
            2340,
            vec![(M, 430, true), (M, 720, true)],
            None,
        ),
        (
            t!(
                "Черновики не помещаются в норму",
                "Drafts beyond the target"
            ),
            2100,
            1972,
            vec![
                (M, 800, true),
                (M, 700, true),
                (D, 520, true),
                (D, 480, false),
            ],
            None,
        ),
        (
            t!("Чуть больше нормы", "A little over"),
            2100,
            1972,
            vec![(M, 600, true), (M, 740, true), (M, 690, true)],
            None,
        ),
        (
            t!("Сильно больше нормы", "Far over"),
            2100,
            2100,
            vec![
                (M, 500, true),
                (M, 900, true),
                (M, 1300, true),
                (D, 200, true),
            ],
            None,
        ),
        (
            t!(
                "Ничего не съедено, черновик ждёт",
                "Nothing eaten, a draft waits"
            ),
            2100,
            1900,
            vec![(D, 350, true)],
            None,
        ),
        (
            t!("Нормы нет, приёмы есть", "No target, meals logged"),
            0,
            0,
            vec![(M, 430, true), (M, 120, true), (M, 517, true)],
            None,
        ),
        (t!("Нормы нет", "No target"), 0, 0, vec![], None),
        (
            t!("Банк забрал весь день", "The bank took the whole day"),
            1500,
            0,
            vec![(M, 180, true)],
            None,
        ),
    ];
    row()
        .flex_wrap()
        .justify_center()
        .gap(px(20.))
        .children(states.into_iter().enumerate().map(
            |(i, (name, base, effective, shares, picked))| {
                let eaten = shares.iter().filter(|s| s.0 == M).map(|s| s.1).sum();
                let plate = Plate {
                    base,
                    effective,
                    eaten,
                };
                let slices = shares.into_iter().enumerate().map(|(i, s)| share(i, s));
                panel(l, name, {
                    PlateView::new(
                        gpui::ElementId::Name(format!("state-{i}").into()),
                        plate,
                        TODAY,
                        String::new(),
                    )
                    .slices(slices.collect())
                    .picks(picked, |_, _, _| {}, |_, _, _| {})
                    .set_targets(Box::new(|_, _, _| {}))
                })
                .items_center()
                .pb(px(24.))
            },
        ))
}

fn drafts(l: &Look) -> gpui::Div {
    let on: OnDraft = Rc::new(|_, _, _| {});
    let mut lunch = mock::lunch();
    lunch.refinements = vec![
        t!("хлеба больше", "more bread").into(),
        t!("без сметаны", "no sour cream").into(),
    ];
    lunch.auto_confirm_at = Some(crate::fmt::Clock::hm(19, 5));
    let mut queued = mock::eclair_processing();
    queued.id = 120;
    queued.status = Status::Queued;
    queued.just_now = false;
    queued.meal = crate::model::MealType::Breakfast;
    queued.from = crate::fmt::Clock::hm(8, 20);
    queued.to = queued.from;
    queued.photos = vec![crate::photo::mock_key("oatmeal")];
    queued.photo_count = 1;
    let mut stale: Draft = mock::eclair_processing();
    stale.id = 121;
    stale.status = Status::Ready;
    stale.just_now = false;
    stale.photo_count = 3;
    stale.stale_before = Some(290);
    stale.added_photos = 1;
    stale.recounted = true;
    stale.proposal = Some(crate::model::draft::Proposal {
        raw: None,
        title: t!(
            "Эклер, чай и\u{00A0}печенье",
            "Eclair, tea and\u{00A0}cookies"
        )
        .into(),
        items: vec![
            Item::new(t!("Эклер", "Eclair"), 80., 262),
            Item::new(t!("Печенье", "Cookies"), 20., 85),
        ],
        kcal: 375,
        kcal_pm: Some(50),
        macros: crate::model::Macros::new(5., 18., 45., 1.),
        confidence: Confidence::Medium,
    });
    let mut edit = mock::lunch();
    edit.id = 122;
    edit.status = Status::Edit {
        meal_label: tf!("обед {}", "lunch {}", hz_core::format::clock(13, 5)),
        request: t!(
            "Борща было меньше, полтарелки",
            "Less borscht, half a plate"
        )
        .into(),
        before_kcal: 517,
        note: tf!(
            "борщ: {} вместо 350",
            "borscht: {} instead of 350",
            fmt::grams(175.)
        ),
    };
    if let Some(p) = edit.proposal.as_mut() {
        p.kcal = 395;
    }
    let mut partial = mock::syrniki();
    partial.id = 123;
    partial.question = None;
    partial.confirm_error = Some(
        t!(
            "Не записалось: черновик изменился, пока ты смотрел.",
            "Not logged: the draft changed while you were looking."
        )
        .into(),
    );
    let deck: Vec<Draft> = vec![lunch, mock::syrniki(), stale, partial];
    let cards: Vec<Draft> = vec![
        mock::mug_needs_answer(),
        queued,
        mock::eclair_processing(),
        mock::dinner_collecting(),
        mock::waiting_network(),
        mock::dinner_failed(),
        mock::receipt(),
        mock::not_food(),
        edit,
    ];
    let rows = col()
        .gap(px(10.))
        .child(DayDraftRow::new(mock::today().drafts[0].clone(), false))
        .child(DayDraftRow::new(mock::today().drafts[0].clone(), true))
        .child(DayDraftRow::new(
            DayDraft {
                id: 104,
                version: 1,
                meal: crate::model::MealType::Snack,
                at: crate::fmt::Clock::hm(16, 40),
                title: t!("Что в кружке?", "What's in the mug?").into(),
                kcal: 0,
                approximate: false,
                needs_answer: true,
                photo: Some(crate::photo::mock_key("mug")),
                days: 1,
                macros: Default::default(),
            },
            false,
        ));
    let thread = col()
        .gap(px(10.))
        .child(footnote(
            l,
            &tf!(
                "по чеку «Mix Markt», 22 дек — «Бородинский», {}",
                "from the “Mix Markt” receipt, Dec 22 — “Borodinsky”, {}",
                fmt::grams(400.)
            ),
        ))
        .child(my_bubble(
            l,
            t!("Это была индейка, а не сельдь", "It was turkey, not herring"),
            Some(3),
        ))
        .child(ai_bubble(
            l,
            &tf!(
                "Понял, индейка. Бутерброд теперь 72 вместо 108, весь обед — 517 вместо 553, белка на {} больше.",
                "Got it, turkey. The sandwich is now 72 instead of 108, the whole lunch 517 instead of 553, {} more protein.",
                fmt::grams(4.)
            ),
            false,
        ));
    // Board 03's right column: what a card turns into (CONFIRMED, REJECTED, a partial «Записать все»), and a
    // card swiped right past the threshold.
    let outcomes = col()
        .gap(px(8.))
        .child(toast(
            l,
            Ic::Check,
            tf!("Записал обед · {}", "Logged lunch · {}", fmt::kcal(553.)),
            Some((t!("Отменить", "Undo").into(), Box::new(|_, _, _| {}))),
            Some((
                "t3-confirmed".into(),
                crate::design::UNDO_ONE,
                std::time::Instant::now(),
            )),
        ))
        .child(toast(
            l,
            Ic::Ban,
            t!(
                "Не еда — убрал. Это фото больше не загружу",
                "Not food — removed. I won't upload this photo again"
            ),
            Some((t!("Вернуть", "Undo").into(), Box::new(|_, _, _| {}))),
            Some((
                "t3-rejected".into(),
                crate::design::UNDO_ONE,
                std::time::Instant::now(),
            )),
        ))
        .child(toast(
            l,
            Ic::TriangleAlert,
            t!("Записал 2 · 1 не вышло", "Logged 2 · 1 failed"),
            Some((t!("Повторить", "Retry").into(), Box::new(|_, _, _| {}))),
            None,
        ));
    // The cards of «Нашлось» as the deck draws them; the last one thrown to the right past the threshold.
    let still = gpui::ScrollHandle::new();
    let deck_of = |d: &Draft, offset: f32| {
        div().relative().h(px(560.)).overflow_hidden().child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(offset))
                .right(px(-offset))
                .child(crate::screens::inbox::card::deck_card(
                    l,
                    crate::screens::inbox::card::CardArgs {
                        d,
                        today: mock::TODAY,
                        on: &on,
                        top: false,
                        photo: 0,
                        on_photo: std::rc::Rc::new(|_, _, _| {}),
                        width: 358.,
                        inset: 0.,
                        scroll: &still,
                        offset,
                        text: 1.,
                        tight: false,
                        short: false,
                        all: true,
                    },
                )),
        )
    };
    let swiped = deck_of(&mock::lunch(), 110.);
    col()
        .gap(px(10.))
        .child(text(
            l,
            H2,
            l.p.ink,
            t!("Карточка стопки", "A card of the stack"),
        ))
        .children(deck.iter().map(|d| deck_of(d, 0.)))
        .child(section(
            l,
            t!("в пути и без ответа", "on the way, without an answer"),
            None,
        ))
        .children(cards.iter().map(|d| draft_card(l, d, on.clone())))
        .child(section(l, t!("в «сегодня»", "in “today”"), None))
        .child(rows)
        .child(section(
            l,
            t!("что становится с карточкой", "what becomes of a card"),
            None,
        ))
        .child(outcomes)
        .child(section(
            l,
            t!(
                "свайп вправо после порога",
                "swipe right past the threshold"
            ),
            None,
        ))
        .child(swiped)
        .child(section(l, t!("поправка", "correction"), None))
        .child(thread)
}

fn charts(l: &Look) -> gpui::Div {
    let month = mock::calories_month();
    let weight = mock::weight_month();
    let kcal = card(l)
        .px(px(14.))
        .pt(px(14.))
        .pb(px(12.))
        .gap(px(10.))
        .child(
            row()
                .justify_between()
                .child(text(
                    l,
                    H3,
                    l.p.ink,
                    t!("Калории по дням", "Calories by day"),
                ))
                .child(text(
                    l,
                    CAPTION,
                    l.p.ink3,
                    t!("удержи и веди", "hold and drag"),
                )),
        )
        .child(calories_chart(
            l,
            &month,
            Some(28),
            tf!(
                "Калории за месяц, {} в счёте, в среднем {}",
                "Calories this month, {} counted, {} on average",
                fmt::count(26, fmt::words::DAYS),
                fmt::int(2061)
            ),
        ))
        .child(calories_legend(l))
        .children(month.not_counted().map(|s| {
            text(
                l,
                CAPTION,
                l.p.ink3,
                tf!(
                    "{s} (меньше половины нормы).",
                    "{s} (under half the target)."
                ),
            )
        }));
    let w = card(l)
        .px(px(14.))
        .pt(px(14.))
        .pb(px(12.))
        .gap(px(10.))
        .child(text(l, H3, l.p.ink, t!("Вес", "Weight")))
        .child(weight_chart(
            l,
            &weight,
            t!(
                "Вес по расчёту и на весах",
                "Weight, estimated and on the scale"
            )
            .into(),
        ));
    let dlg = div()
        .relative()
        .h(px(260.))
        .rounded(px(20.))
        .bg(l.p.overlay.scrim)
        .child(dialog(
            l,
            t!("Выйти?", "Sign out?"),
            t!(
                "Фото на телефоне и черновики на сервере останутся.",
                "Photos on the phone and drafts on the server stay."
            ),
            vec![
                Btn::new("d-out", BtnKind::DangerOutline, BtnSize::M)
                    .label(t!("Выйти", "Sign out"))
                    .icon(Ic::LogOut)
                    .block()
                    .into_any_element(),
                Btn::new("d-cancel", BtnKind::Tertiary, BtnSize::M)
                    .label(t!("Отмена", "Cancel"))
                    .block()
                    .into_any_element(),
            ],
        ));
    col()
        .gap(px(24.))
        .child(panel(
            l,
            t!("Графики", "Charts"),
            col().gap(px(10.)).child(kcal).child(w),
        ))
        .child(panel(l, t!("Диалог", "Dialog"), dlg))
}

impl Render for Specimens {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let body: AnyElement = match self.page {
            Page::Controls => controls(self, &l, window).into_any_element(),
            Page::Day => day(&l).into_any_element(),
            Page::Drafts => drafts(&l).into_any_element(),
            Page::Charts => charts(&l).into_any_element(),
            Page::Plates => plates(&l).into_any_element(),
        };
        div()
            .id("specimens")
            .size_full()
            .bg(l.p.bg)
            .font_family(crate::design::UI_FONT)
            .text_color(l.p.ink)
            .overflow_y_scroll()
            .child(col().px(px(16.)).py(px(20.)).child(body))
    }
}

/// The motion pieces live, for the desktop's film strip (`hvatit --motion <dir>`): `go` changes the number, pours
/// water and sends a photo.
#[derive(Default)]
pub struct MotionDemo {
    gone: bool,
    landed: bool,
}

impl MotionDemo {
    pub fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.gone = true;
        let Some(from) = crate::marks::bounds("demo-from") else {
            return;
        };
        let this = cx.entity();
        crate::motion::fly(
            crate::motion::Flight {
                photo: "mock:borscht".into(),
                from,
                to: crate::motion::Landing::Mark("demo-to".into()),
                radius: (18., 20.),
            },
            move |_, cx| {
                this.update(cx, |d, cx| {
                    d.landed = true;
                    cx.notify()
                })
            },
            window,
            cx,
        );
    }
}

impl Render for MotionDemo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let k = crate::motion::pop("demo-pop", self.landed as u64, false, window, cx);
        let flying = crate::motion::flying(window, cx);
        col()
            .relative()
            .size_full()
            .bg(p.bg)
            .font_family(crate::design::UI_FONT)
            .p(px(16.))
            .gap(px(12.))
            .child(crate::motion::Odometer::new(
                "demo-odo",
                if self.gone { "1\u{202F}067" } else { "905" },
                crate::design::NUM_PLATE,
                p.ink,
            ))
            .child(
                row()
                    .justify_between()
                    .child(crate::marks::marked(
                        "demo-from",
                        crate::photo::PhotoTile::new("mock:borscht", 72.),
                    ))
                    .child(crate::marks::marked(
                        "demo-to",
                        div()
                            .size(px(48.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(crate::photo::PhotoTile::round(
                                if self.landed { "mock:borscht" } else { "" },
                                40. * k,
                            )),
                    )),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(90.))
                    .rounded(px(20.))
                    .overflow_hidden()
                    .bg(p.water_tint)
                    .child(
                        crate::motion::Water::new(
                            "demo-water",
                            if self.gone { 0.7 } else { 0.3 },
                            p.water,
                        )
                        .radius(20.),
                    ),
            )
            .children(flying)
    }
}
