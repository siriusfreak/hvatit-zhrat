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
        charts::{calories_chart, calories_legend, calories_table, weight_chart},
        chips::{
            Confidence, TagKind, answer_chip, confidence, option_chip, refinement_chip, tag,
            voice_chip,
        },
        col,
        controls::{radio_row, segmented, stepper, toggle},
        draft::{OnDraft, day_draft_row, draft_card},
        field::{Composer, FieldNote, TextField, normalize_key},
        meters::{bank_day, macro_card, macro_rows, movement_card, water_card},
        overlay::{dialog, toast},
        plate::{SHEET, mini_ring, plate},
        row,
        surface::{BannerKind, ListRow, Trailing, banner, card, empty_state, group, section},
        text,
        thread::{ItemLine, ai_bubble, footnote, item_row, my_bubble},
    },
    design::{CAPTION, H2, H3, LABEL, Look, look},
    fmt,
    icons::Ic,
    mock,
    model::{
        day::{DayDraft, MacroKind, MacroMeter, Plate},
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
}

impl Page {
    pub const ALL: [Page; 4] = [Page::Controls, Page::Day, Page::Drafts, Page::Charts];

    /// «C1».
    pub fn code(self) -> &'static str {
        match self {
            Page::Controls => "C1",
            Page::Day => "C2",
            Page::Drafts => "C3",
            Page::Charts => "C4",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Page::Controls => "controls",
            Page::Day => "day",
            Page::Drafts => "drafts",
            Page::Charts => "charts",
        }
    }

    /// The height of the page in a 390-wide window.
    pub fn height(self) -> f32 {
        match self {
            Page::Controls => 1400.,
            Page::Day => 1900.,
            Page::Drafts => 4120.,
            Page::Charts => 1250.,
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
        let key = cx
            .new(|cx| TextField::new("XXXX-XXXX", KeyboardKind::Default, window, cx).numeric(true));
        let key_error = cx.new(|cx| {
            let mut f =
                TextField::new("XXXX-XXXX", KeyboardKind::Default, window, cx).numeric(true);
            f.set_value(&normalize_key("7k3mq9px"), window, cx);
            f.set_note(
                FieldNote::Error(
                    "Ключ устарел: он живёт 15 минут. Попроси новый — /app в боте.".into(),
                ),
                cx,
            );
            f
        });
        let weight = cx.new(|cx| {
            let mut f = TextField::new("", KeyboardKind::Decimal, window, cx)
                .with_unit("кг")
                .with_height(52.);
            f.set_value("84", window, cx);
            f
        });
        let composer = cx.new(|cx| Composer::new("Поправить словами…", window, cx));
        let recording = cx.new(|cx| {
            let mut c = Composer::new("Поправить словами…", window, cx);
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

fn controls(this: &Specimens, l: &Look) -> gpui::Div {
    let buttons = col()
        .gap(px(10.))
        .child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Btn::new("b-primary", BtnKind::Primary, BtnSize::S)
                        .label("Подтвердить")
                        .icon(Ic::Check),
                )
                .child(
                    Btn::new("b-pressed", BtnKind::Primary, BtnSize::S)
                        .label("Нажата")
                        .pressed(true),
                )
                .child(
                    Btn::new("b-disabled", BtnKind::Primary, BtnSize::S)
                        .label("Недоступна")
                        .disabled(true),
                )
                .child(
                    Btn::new("b-busy", BtnKind::Primary, BtnSize::S)
                        .label("Ждём")
                        .busy(true),
                ),
        )
        .child(
            row()
                .gap(px(8.))
                .child(Btn::new("b-second", BtnKind::Secondary, BtnSize::S).label("Поправить"))
                .child(
                    Btn::new("b-tint", BtnKind::Tint, BtnSize::S)
                        .label("Вставить")
                        .icon(Ic::ClipboardPaste),
                )
                .child(Btn::new("b-tert", BtnKind::Tertiary, BtnSize::S).label("Не еда")),
        )
        .child(
            row()
                .gap(px(8.))
                .child(
                    Btn::new("b-danger", BtnKind::DangerOutline, BtnSize::S).label("Удалить чек"),
                )
                .child(Btn::new("b-dtext", BtnKind::DangerText, BtnSize::S).label("Удалить"))
                .child(
                    Btn::new("b-water", BtnKind::Water, BtnSize::S)
                        .label("+250\u{00A0}мл")
                        .icon(Ic::Plus),
                ),
        )
        .child(
            row()
                .gap(px(8.))
                .child(icon_button(l, "ib-mic", Ic::Mic, true, "Голосом", noop()))
                .child(icon_button(
                    l,
                    "ib-more",
                    Ic::Ellipsis,
                    false,
                    "Ещё",
                    noop(),
                ))
                .child(add_key(l, noop())),
        )
        .child(
            Btn::new("b-large", BtnKind::Primary, BtnSize::L)
                .label("Войти")
                .icon(Ic::LogIn)
                .block(),
        )
        .child(
            Btn::new("b-dock", BtnKind::Primary, BtnSize::Dock)
                .label("Подтвердить все · 2 · ≈\u{00A0}983\u{00A0}ккал")
                .icon(Ic::CheckCheck)
                .block(),
        );
    let chips = col()
        .gap(px(10.))
        .child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .child(answer_chip(l, "c-oil", "На масле", true, noop()))
                .child(answer_chip(l, "c-oven", "В духовке", false, noop()))
                .child(voice_chip(l, "c-voice", noop()))
                .child(refinement_chip(l, "c-more", "порция больше", noop())),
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
                    "нужен ответ",
                ))
                .child(tag(l, TagKind::Accent, Some(Ic::Sparkles), "ИИ пересчитал")),
        )
        .child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .child(tag(l, TagKind::Good, Some(Ic::Check), "в норме"))
                .child(tag(l, TagKind::Warn, Some(Ic::TriangleAlert), "маловато"))
                .child(tag(l, TagKind::Bad, Some(Ic::TriangleAlert), "перебор 160"))
                .child(tag(
                    l,
                    TagKind::Warn,
                    Some(Ic::PiggyBank),
                    format!("банк {}", fmt::signed(-128)),
                ))
                .child(tag(
                    l,
                    TagKind::Water,
                    Some(Ic::GlassWater),
                    "1,25\u{00A0}л",
                ))
                .child(tag(l, TagKind::Plain, None, "в калории не идёт")),
        )
        .child(
            row()
                .gap(px(10.))
                .child(toggle(l, "t-on", "Включено", true, false, noop()))
                .child(toggle(l, "t-off", "Выключено", false, false, noop()))
                .child(toggle(l, "t-dis", "Недоступно", true, true, noop()))
                .child(div().flex_1().child(segmented(
                    l,
                    "period",
                    &["Неделя", "Месяц", "Год"],
                    1,
                    |_, _, _| {},
                ))),
        )
        .child(
            row()
                .gap(px(8.))
                .child(option_chip(
                    l,
                    "o-3",
                    "3 дня",
                    &fmt::signed(-176),
                    false,
                    noop(),
                ))
                .child(option_chip(
                    l,
                    "o-5",
                    "5 дней",
                    &fmt::signed(-106),
                    true,
                    noop(),
                ))
                .child(option_chip(
                    l,
                    "o-7",
                    "7 дней",
                    &fmt::signed(-75),
                    false,
                    noop(),
                )),
        )
        .child(stepper(l, "grams", "100", "грамм", noop(), noop()))
        .child(
            group(l)
                .child(radio_row(
                    l,
                    "pal-1",
                    text(l, LABEL, l.p.ink, "Сидячий ×1,2").into_any_element(),
                    Some("офис, мало хожу"),
                    false,
                    true,
                    noop(),
                ))
                .child(radio_row(
                    l,
                    "pal-2",
                    text(l, LABEL, l.p.ink, "Лёгкий ×1,4").into_any_element(),
                    Some("прогулки, 1–2 тренировки в неделю"),
                    true,
                    false,
                    noop(),
                )),
        );
    let fields = col()
        .gap(px(10.))
        .child(this.key.clone())
        .child(this.key_error.clone())
        .child(this.weight.clone())
        .child(this.composer.clone())
        .child(this.recording.clone());
    col()
        .gap(px(24.))
        .child(panel(l, "Кнопки", buttons))
        .child(panel(l, "Чипы, метки, переключатели", chips))
        .child(panel(l, "Поля и поправка", fields))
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
                div().py(px(14.)).child(plate(
                    l,
                    gpui::ElementId::Name(format!("plate-{i}").into()),
                    *pl,
                    SHEET,
                    String::new(),
                    Some(Box::new(|_, _, _| {})),
                ))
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
            "сегодня",
            text(l, CAPTION, l.p.ink2, "−200 +72 прогулка = 1 972"),
            2100,
            1972,
            "Сегодня: норма 1 972, банк минус 128".into(),
        ))
        .child(div().border_t_1().border_color(l.p.line).child(bank_day(
            l,
            "вс, 27 дек",
            text(l, CAPTION, l.p.ink2, "−200 = 1 900"),
            2100,
            1900,
            "Воскресенье, 27 декабря: норма 1 900, банк минус 200".into(),
        )));
    let mut rows = group(l);
    let r1 = ListRow {
        icon: Some(Ic::Bell),
        subtitle: Some("приёмы пищи, вода, итог дня, черновики".into()),
        trailing: Trailing::Chevron,
        first: true,
        ..ListRow::new("row-1", "Напоминания")
    };
    let r2 = ListRow {
        icon: Some(Ic::KeyRound),
        trailing: Trailing::ValueChevron("412 приёмов".into()),
        ..ListRow::new("row-2", "Ключ из Telegram")
    };
    let r3 = ListRow {
        icon: Some(Ic::Trash),
        danger: true,
        ..ListRow::new("row-3", "Удалить аккаунт и данные")
    };
    rows = rows
        .child(r1.render(l, None))
        .child(r2.render(l, None))
        .child(r3.render(l, None));
    let toasts = col()
        .gap(px(8.))
        .child(toast(
            l,
            Ic::Check,
            "Записал 2 приёма · 983\u{00A0}ккал",
            Some(("Отменить".into(), Box::new(|_, _, _| {}))),
            Some(("t1".into(), crate::design::UNDO_ALL)),
        ))
        .child(toast(
            l,
            Ic::TriangleAlert,
            "Записал 2 · 1 не вышло",
            Some(("Повторить".into(), Box::new(|_, _, _| {}))),
            None,
        ))
        .child(toast(
            l,
            Ic::WifiOff,
            "Нет связи — фото подождут и уйдут сами",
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
            "Нет связи — показываю сохранённое в 13:40. Фото уйдут сами.",
            None,
        ))
        .child(banner(
            l,
            "bn-2",
            BannerKind::Error,
            Ic::ChefHat,
            None,
            "Повар задумался: сервер не ответил. Фото целы.",
            Some(("Повторить", Box::new(|_, _, _| {}))),
        ))
        .child(banner(
            l,
            "bn-3",
            BannerKind::Attention,
            Ic::ScanEye,
            Some("ИИ не видит фото"),
            "Нет согласия: снимки ждут на телефоне и не уходят.",
            Some(("Согласиться", Box::new(|_, _, _| {}))),
        ))
        .child(banner(
            l,
            "bn-4",
            BannerKind::Water,
            Ic::HeartPulse,
            Some("Нужен Health Connect"),
            "На этом Android его нет или он устарел.",
            Some(("Установить", Box::new(|_, _, _| {}))),
        ));
    let empty = card(l).child(empty_state(
        l,
        Ic::ChartColumn,
        110.,
        "Пока нет ни одного законченного дня",
        "Первый столбец появится завтра утром.",
        None,
    ));
    col()
        .gap(px(24.))
        .child(panel(l, "Тарелка · состояния", plate_grid))
        .child(panel(l, "Мини-тарелки календаря", rings))
        .child(panel(
            l,
            "Шкалы БЖУ",
            col()
                .gap(px(10.))
                .child(macro_rows(l, &meters))
                .child(macro_card(l, &meters)),
        ))
        .child(panel(
            l,
            "Вода и движение",
            row()
                .items_stretch()
                .gap(px(10.))
                .child(water_card(l, today.water, noop()))
                .children(today.movement.as_ref().map(|m| movement_card(l, m))),
        ))
        .child(panel(l, "Банк по дням", bank))
        .child(panel(l, "Строки списка", rows))
        .child(panel(l, "Тосты", toasts))
        .child(panel(
            l,
            "Баннеры и пустое",
            col().gap(px(10.)).child(banners).child(empty),
        ))
}

fn drafts(l: &Look) -> gpui::Div {
    let on: OnDraft = Rc::new(|_, _, _| {});
    let mut lunch = mock::lunch();
    lunch.refinements = vec!["хлеба больше".into(), "без сметаны".into()];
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
        title: "Эклер, чай и\u{00A0}печенье".into(),
        items: vec![Item::new("Эклер", 80., 262), Item::new("Печенье", 20., 85)],
        kcal: 375,
        kcal_pm: Some(50),
        macros: crate::model::Macros::new(5., 18., 45., 1.),
        confidence: Confidence::Medium,
    });
    let mut edit = mock::lunch();
    edit.id = 122;
    edit.status = Status::Edit {
        meal_label: "обед 13:05".into(),
        request: "Борща было меньше, полтарелки".into(),
        before_kcal: 517,
        note: "борщ: 175 г вместо 350".into(),
    };
    if let Some(p) = edit.proposal.as_mut() {
        p.kcal = 395;
    }
    let mut partial = mock::syrniki();
    partial.id = 123;
    partial.question = None;
    partial.confirm_error = Some("Не записалось: черновик изменился, пока ты смотрел.".into());
    let cards: Vec<Draft> = vec![
        lunch,
        mock::syrniki(),
        mock::mug_needs_answer(),
        queued,
        mock::eclair_processing(),
        mock::dinner_collecting(),
        mock::waiting_network(),
        mock::dinner_failed(),
        mock::receipt(),
        mock::not_food(),
        stale,
        edit,
        partial,
    ];
    let rows = col()
        .gap(px(10.))
        .child(day_draft_row(l, &mock::today().drafts[0], noop(), noop()))
        .child(day_draft_row(
            l,
            &DayDraft {
                id: 104,
                version: 1,
                meal: crate::model::MealType::Snack,
                at: crate::fmt::Clock::hm(16, 40),
                title: "Что в кружке?".into(),
                kcal: 0,
                approximate: false,
                needs_answer: true,
                photo: Some(crate::photo::mock_key("mug")),
            },
            noop(),
            noop(),
        ));
    let items = [
        ItemLine {
            name: "Хлеб бородинский".into(),
            grams: "60\u{00A0}г".into(),
            kcal: 125,
            footnote: true,
            was: None,
        },
        ItemLine {
            name: "Индейка запечённая".into(),
            grams: "50\u{00A0}г".into(),
            kcal: 72,
            footnote: false,
            was: Some(("сельдь слабосолёная".into(), 108)),
        },
        ItemLine {
            name: "Огурцы и помидоры".into(),
            grams: "140\u{00A0}г".into(),
            kcal: 27,
            footnote: false,
            was: None,
        },
    ];
    let thread = col()
        .gap(px(10.))
        .child(group(l).children(items.iter().enumerate().map(|(i, it)| item_row(l, it, 42., i == 0))))
        .child(footnote(l, "по чеку «Mix Markt», 22 дек — «Бородинский», 400\u{00A0}г"))
        .child(my_bubble(l, "Это была индейка, а не сельдь", Some(3)))
        .child(ai_bubble(l, "Понял, индейка. Бутерброд теперь 72 вместо 108, весь обед — 517 вместо 553, белка на 4 г больше.", false));
    // Board 03's right column: what a card turns into (CONFIRMED, REJECTED, a partial «Подтвердить все»), and a
    // card swiped right past the threshold.
    let outcomes = col()
        .gap(px(8.))
        .child(toast(
            l,
            Ic::Check,
            "Записал обед · 553\u{00A0}ккал",
            Some(("Отменить".into(), Box::new(|_, _, _| {}))),
            Some(("t3-confirmed".into(), crate::design::UNDO_ONE)),
        ))
        .child(toast(
            l,
            Ic::Ban,
            "Не еда — убрал. Это фото больше не загружу",
            Some(("Вернуть".into(), Box::new(|_, _, _| {}))),
            Some(("t3-rejected".into(), crate::design::UNDO_ONE)),
        ))
        .child(toast(
            l,
            Ic::TriangleAlert,
            "Записал 2 · 1 не вышло",
            Some(("Повторить".into(), Box::new(|_, _, _| {}))),
            None,
        ));
    let (ground, moving) = crate::screens::inbox::inbox::swipe_frame(
        l,
        168.,
        true,
        draft_card(l, &mock::lunch(), on.clone()),
    );
    let swiped = div()
        .relative()
        .overflow_hidden()
        .rounded(px(20.))
        .children(ground)
        .child(moving);
    col()
        .gap(px(10.))
        .child(text(l, H2, l.p.ink, "Черновик · все статусы"))
        .children(cards.iter().map(|d| draft_card(l, d, on.clone())))
        .child(section(l, "в «сегодня»", None))
        .child(rows)
        .child(section(l, "что становится с карточкой", None))
        .child(outcomes)
        .child(section(l, "свайп вправо после порога", None))
        .child(swiped)
        .child(section(l, "поправка", None))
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
                .child(text(l, H3, l.p.ink, "Калории по дням"))
                .child(text(l, CAPTION, l.p.ink3, "удержи и веди")),
        )
        .child(calories_chart(
            l,
            &month,
            Some(28),
            "Калории за месяц, 26 дней в счёте, в среднем 2 061".into(),
        ))
        .child(calories_legend(l))
        .children(month.not_counted().map(|s| {
            text(
                l,
                CAPTION,
                l.p.ink3,
                format!("{s} (меньше половины нормы)."),
            )
        }));
    let w = card(l)
        .px(px(14.))
        .pt(px(14.))
        .pb(px(12.))
        .gap(px(10.))
        .child(text(l, H3, l.p.ink, "Вес"))
        .child(weight_chart(l, &weight, "Вес по расчёту и на весах".into()));
    let table: Vec<_> = month
        .days
        .iter()
        .rev()
        .skip(1)
        .take(5)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let dlg = div()
        .relative()
        .h(px(260.))
        .rounded(px(20.))
        .bg(l.p.overlay.scrim)
        .child(dialog(
            l,
            "Выйти?",
            "Фото на телефоне и черновики на сервере останутся.",
            vec![
                Btn::new("d-out", BtnKind::DangerOutline, BtnSize::M)
                    .label("Выйти")
                    .icon(Ic::LogOut)
                    .block()
                    .into_any_element(),
                Btn::new("d-cancel", BtnKind::Tertiary, BtnSize::M)
                    .label("Отмена")
                    .block()
                    .into_any_element(),
            ],
        ));
    col()
        .gap(px(24.))
        .child(panel(l, "Графики", col().gap(px(10.)).child(kcal).child(w)))
        .child(panel(l, "Таблица", calories_table(l, &table)))
        .child(panel(l, "Диалог", dlg))
}

impl Render for Specimens {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let body: AnyElement = match self.page {
            Page::Controls => controls(self, &l).into_any_element(),
            Page::Day => day(&l).into_any_element(),
            Page::Drafts => drafts(&l).into_any_element(),
            Page::Charts => charts(&l).into_any_element(),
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
