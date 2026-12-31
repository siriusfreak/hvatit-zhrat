//! S10–S12 · Норма — `/onboarding/targets/1…3` (step 6 of the onboarding; also Settings → профиль)
//! (DESIGN.md §10), and their sheets «Задать вручную» and «Часовой пояс».
//!
//! S10 «Посчитаем норму»: sex (segmented), age and height side by side, weight, «Брать вес из Здоровья»; the
//! server's messages for out-of-range values, in «ты». S11: the activity levels with their factor and an example
//! (radio rows), the goals as chips. S12 «Твоя норма»: the norm, the formula in words (BMR × PAL = расход, расход
//! − goal = норма), the macros, fiber and water by the bot's rules, «Задать вручную» (four numbers,
//! `SetManualTargets`) and the time zone. The numbers follow every change at once (the bot's formulas, confirmed by
//! `PreviewTargets`); «Сохранить и начать» saves the profile (`UpdateProfile`) and ends the onboarding, from
//! Settings it is «Сохранить» and returns there.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, HighlightStyle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    StyledText, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use hz_core::platform::KeyboardKind;

use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        chips::answer_chip,
        col,
        controls::{segmented, toggle},
        dateline,
        field::{FieldEvent, FieldNote, TextField},
        row,
        surface::group,
        text,
    },
    design::{BODY, CAPTION, H1, H2, H3, LABEL, Look, NUM_HERO, NUM_M, R_CARD, look},
    fmt,
    icons::{Ic, icon},
    keyboard::{pinned_sheet, show_spot, spot},
    marks,
    screens::{
        onboarding::{
            flow,
            kit::{self, Ends, SRow, bottom, dots, radio, rows, screen_with, top},
        },
        settings::account::{
            ACTIVITIES, AccountEvent, AccountStore, Busy, Derived, Goal, ManualTargets, Sex, Step,
            ZONES, activity_of, factor_text, parse_decimal, parse_int, zone_city, zone_label,
            zone_offset,
        },
    },
    shell::{
        Env,
        routes::{Route, Sheet, TargetsStep},
    },
};

/// «Норма · 1 из 3».
fn title(step: TargetsStep) -> &'static str {
    match step {
        TargetsStep::About => t!("Норма · 1 из 3", "Target · 1 of 3"),
        TargetsStep::Activity => t!("Норма · 2 из 3", "Target · 2 of 3"),
        TargetsStep::Result => t!("Норма · 3 из 3", "Target · 3 of 3"),
    }
}

/// The wizard is behind: the onboarding ends on «Сегодня»; from Settings the three steps leave the stack.
fn leave(env: &Env, cx: &mut App) {
    if flow::onboarding(env, cx) {
        flow::advance(env, Step::Targets, cx);
        return;
    }
    let (tab, stack) = {
        let n = env.nav.read(cx);
        let stack: Vec<Route> = n
            .stack()
            .iter()
            .filter(|r| !matches!(r, Route::Targets(_)))
            .cloned()
            .collect();
        (n.tab(), stack)
    };
    env.nav.update(cx, |n, cx| n.reset(tab, stack, None, cx));
}

/// A field of S10: the label over a 52 field with its unit.
fn labelled(l: &Look, label: &str, field: &Entity<TextField>) -> AnyElement {
    col()
        .flex_1()
        .min_w_0()
        .child(text(l, LABEL, l.p.ink2, label.to_string()))
        .child(div().mt(px(6.)).child(field.clone()))
        .into_any_element()
}

pub struct TargetsScreen {
    env: Env,
    account: Entity<AccountStore>,
    pub step: TargetsStep,
    age: Option<Entity<TextField>>,
    height: Option<Entity<TextField>>,
    weight: Option<Entity<TextField>>,
    _subs: Vec<Subscription>,
}

impl TargetsScreen {
    pub fn new(env: Env, step: TargetsStep, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let mut subs = vec![
            cx.observe(&account, |this, _, cx| {
                this.show_errors(cx);
                cx.notify();
            }),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if this.step == TargetsStep::Result && *ev == AccountEvent::ProfileSaved {
                    leave(&this.env, cx);
                }
            }),
        ];
        let (mut age, mut height, mut weight) = (None, None, None);
        if step == TargetsStep::About {
            if !flow::onboarding(&env, cx) {
                account.update(cx, |a, cx| a.open_wizard(cx));
            }
            let draft = account.read(cx).wizard.draft.clone();
            let make = |placeholder: &str,
                        unit: &str,
                        kind: KeyboardKind,
                        value: Option<String>,
                        window: &mut Window,
                        cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut f = TextField::new(placeholder, kind, window, cx)
                        .with_unit(unit)
                        .with_height(52.);
                    if let Some(v) = value {
                        f.set_value(&v, window, cx);
                    }
                    f
                })
            };
            let a = make(
                "",
                t!("лет", "yrs"),
                KeyboardKind::Number,
                draft.age.map(|v| v.to_string()),
                window,
                cx,
            );
            let h = make(
                "",
                t!("см", "cm"),
                KeyboardKind::Number,
                draft.height_cm.map(|v| v.to_string()),
                window,
                cx,
            );
            let w = make(
                "",
                fmt::units::kg(),
                KeyboardKind::Decimal,
                draft
                    .weight_kg
                    .map(|v| fmt::decimal(v, 1).replace(fmt::THIN, "")),
                window,
                cx,
            );
            subs.push(cx.subscribe(&a, |this, _, ev: &FieldEvent, cx| {
                if let FieldEvent::Changed(v) = ev {
                    let v = parse_int(v);
                    this.account
                        .update(cx, |s, cx| s.edit_draft(|d| d.age = v, cx));
                }
            }));
            subs.push(cx.subscribe(&h, |this, _, ev: &FieldEvent, cx| {
                if let FieldEvent::Changed(v) = ev {
                    let v = parse_int(v);
                    this.account
                        .update(cx, |s, cx| s.edit_draft(|d| d.height_cm = v, cx));
                }
            }));
            subs.push(cx.subscribe(&w, |this, _, ev: &FieldEvent, cx| {
                if let FieldEvent::Changed(v) = ev {
                    let v = parse_decimal(v);
                    this.account
                        .update(cx, |s, cx| s.edit_draft(|d| d.weight_kg = v, cx));
                }
            }));
            age = Some(a);
            height = Some(h);
            weight = Some(w);
        }
        let mut s = Self {
            env,
            account,
            step,
            age,
            height,
            weight,
            _subs: subs,
        };
        s.show_errors(cx);
        s
    }

    /// The server's messages under the fields of S10.
    fn show_errors(&mut self, cx: &mut Context<Self>) {
        let e = self.account.read(cx).wizard.errors.clone();
        let note = |m: Option<&'static str>| match m {
            Some(m) => FieldNote::Error(m.into()),
            None => FieldNote::None,
        };
        for (f, n) in [
            (&self.age, note(e.age)),
            (&self.height, note(e.height)),
            (&self.weight, note(e.weight)),
        ] {
            if let Some(f) = f {
                f.update(cx, |f, cx| f.set_note(n, cx));
            }
        }
    }

    fn top_bar(&self, l: &Look, cx: &Context<Self>) -> gpui::Div {
        let onboarding = flow::onboarding(&self.env, cx);
        top(
            l,
            kit::back(&self.env, &Route::Targets(self.step), cx),
            title(self.step),
            onboarding.then(|| dots(l, Step::Targets)),
        )
    }

    fn about(&mut self, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let l = look(cx);
        let p = l.p;
        let (draft, sex_error) = {
            let w = &self.account.read(cx).wizard;
            (w.draft.clone(), w.errors.sex)
        };
        let account = self.account.clone();
        let sex = segmented(
            &l,
            "targets-sex",
            &[Sex::Male.label(), Sex::Female.label()],
            match draft.sex {
                Some(Sex::Male) => 0,
                Some(Sex::Female) => 1,
                None => usize::MAX,
            },
            move |i, _, cx| {
                let s = Sex::ALL[i];
                account.update(cx, |a, cx| a.edit_draft(|d| d.sex = Some(s), cx))
            },
        );
        let sex_note = match sex_error {
            Some(m) => text(&l, LABEL, p.bad_ink, m).mt(px(6.)),
            None => text(
                &l,
                CAPTION,
                p.ink3,
                t!(
                    "От пола зависит формула расхода.",
                    "The energy formula depends on sex."
                ),
            )
            .mt(px(4.)),
        };
        let account = self.account.clone();
        let from_health = draft.weight_from_health;
        let health = row()
            .gap(px(12.))
            .mt(px(16.))
            .px(px(16.))
            .py(px(12.))
            .bg(p.surface)
            .rounded(px(R_CARD))
            .child(icon(Ic::HeartPulse, 20., p.ink2))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text(
                        &l,
                        BODY.sized(15., 20.),
                        p.ink,
                        t!("Брать вес из Здоровья", "Take weight from Health"),
                    ))
                    .child(text(
                        &l,
                        CAPTION,
                        p.ink3,
                        t!(
                            "норма пересчитается сама после взвешивания",
                            "the target updates itself after a weigh-in"
                        ),
                    )),
            )
            .child(
                div()
                    .relative()
                    .child(toggle(
                        &l,
                        "targets-health-weight-toggle",
                        t!("Брать вес из Здоровья", "Take weight from Health"),
                        from_health,
                        false,
                        move |_, _, cx| {
                            account.update(cx, |a, cx| {
                                a.edit_draft(|d| d.weight_from_health = !from_health, cx)
                            })
                        },
                    ))
                    .child(marks::mark("targets-health-weight")),
            );
        let next = cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
            if this.account.update(cx, |a, cx| a.check_about(cx)) {
                this.env.nav.update(cx, |n, cx| {
                    n.push(Route::Targets(TargetsStep::Activity), cx)
                });
                return;
            }
            // The first thing missing comes to the person: with the keyboard up it may be scrolled out of sight.
            let e = this.account.read(cx).wizard.errors.clone();
            if e.sex.is_some() {
                show_spot("targets-sex", window, cx);
                return;
            }
            let fields = [
                (e.age, &this.age),
                (e.height, &this.height),
                (e.weight, &this.weight),
            ];
            if let Some((_, Some(f))) = fields.into_iter().find(|(e, _)| e.is_some()) {
                f.update(cx, |f, cx| f.show(window, cx));
            }
        });
        let (Some(age), Some(height), Some(weight)) = (&self.age, &self.height, &self.weight)
        else {
            return (col(), col());
        };
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(text(
                &l,
                H1,
                p.ink,
                t!("Посчитаем норму", "Let's find your target"),
            ))
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    t!(
                        "По формуле Миффлина — Сан Жеора, как в боте. Цифры видишь только ты.",
                        "With the Mifflin–St Jeor formula, as in the bot. Only you see the numbers."
                    ),
                )
                .mt(px(8.)),
            )
            .child(text(&l, LABEL, p.ink2, t!("Пол", "Sex")).mt(px(20.)))
            .child(
                col()
                    .relative()
                    .child(
                        div()
                            .mt(px(6.))
                            .relative()
                            .child(sex)
                            .child(marks::mark("targets-sex")),
                    )
                    .child(sex_note)
                    .child(spot("targets-sex")),
            )
            .child(
                row()
                    .items_start()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .relative()
                            .child(labelled(&l, t!("Возраст", "Age"), age))
                            .child(marks::mark("targets-age")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .relative()
                            .child(labelled(&l, t!("Рост", "Height"), height))
                            .child(marks::mark("targets-height")),
                    ),
            )
            .child(
                div()
                    .mt(px(16.))
                    .relative()
                    .child(labelled(&l, t!("Вес", "Weight"), weight))
                    .child(marks::mark("targets-weight")),
            )
            .child(health);
        let foot = bottom(cx, 20., 40.).child(
            Btn::new("targets-next", BtnKind::Primary, BtnSize::L)
                .label(t!("Дальше", "Next"))
                .block()
                .mark("targets-next")
                .on_click(next),
        );
        (body, foot)
    }

    fn activity(&mut self, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let l = look(cx);
        let p = l.p;
        let (draft, goal_error) = {
            let w = &self.account.read(cx).wizard;
            (w.draft.clone(), w.goal_error)
        };
        let current = activity_of(draft.pal).factor;
        let radios: Vec<AnyElement> = ACTIVITIES
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let word = a.word.to_string();
                let line = format!("{} {}", a.word, factor_text(a.factor));
                let title = StyledText::new(line.clone()).with_highlights([
                    (
                        0..word.len(),
                        HighlightStyle {
                            font_weight: Some(gpui::FontWeight::MEDIUM),
                            ..Default::default()
                        },
                    ),
                    (
                        word.len()..line.len(),
                        HighlightStyle {
                            color: Some(p.ink3),
                            ..Default::default()
                        },
                    ),
                ]);
                let account = self.account.clone();
                let factor = a.factor;
                let selected = (current - a.factor).abs() < 1e-9;
                radio(
                    &l,
                    &format!("targets-pal-{i}"),
                    div().child(title).into_any_element(),
                    Some(a.example.into()),
                    selected,
                    Ends::of(i, ACTIVITIES.len()),
                    move |_, _, cx| {
                        account.update(cx, |s, cx| s.edit_draft(|d| d.pal = factor, cx))
                    },
                )
                .into_any_element()
            })
            .collect();
        let chips: Vec<AnyElement> = Goal::ALL
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let account = self.account.clone();
                let g = *g;
                div()
                    .relative()
                    .child(answer_chip(
                        &l,
                        format!("targets-goal-{i}"),
                        &g.chip(),
                        draft.goal == Some(g),
                        move |_, _, cx| {
                            account.update(cx, |s, cx| s.edit_draft(|d| d.goal = Some(g), cx))
                        },
                    ))
                    .child(marks::mark(format!("targets-goal-{i}")))
                    .into_any_element()
            })
            .collect();
        let count = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            if this.account.update(cx, |a, cx| a.preview_targets(cx)) {
                this.env
                    .nav
                    .update(cx, |n, cx| n.push(Route::Targets(TargetsStep::Result), cx));
            }
        });
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(text(
                &l,
                H2,
                p.ink,
                t!("Сколько двигаешься?", "How active are you?"),
            ))
            .child(group(&l).mt(px(10.)).children(radios))
            .child(text(&l, H2, p.ink, t!("Что хочется?", "What's the goal?")).mt(px(18.)))
            .child(row().flex_wrap().gap(px(8.)).mt(px(10.)).children(chips))
            .children(goal_error.map(|m| text(&l, LABEL, p.bad_ink, m).mt(px(8.))));
        let foot = bottom(cx, 20., 40.).child(
            Btn::new("targets-count", BtnKind::Primary, BtnSize::L)
                .label(t!("Посчитать", "Calculate"))
                .block()
                .mark("targets-count")
                .on_click(count),
        );
        (body, foot)
    }

    fn result(&mut self, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let l = look(cx);
        let p = l.p;
        let (derived, zone, today, busy) = {
            let a = self.account.read(cx);
            (
                a.wizard.derived(),
                a.me.zone.clone(),
                a.today,
                a.is_busy(Busy::Profile),
            )
        };
        let onboarding = flow::onboarding(&self.env, cx);
        let Some(d) = derived else {
            // A draft without its numbers (opened before S10/S11 were done): back to the first step.
            let body = col().flex_1().px(px(20.)).pt(px(8.)).child(text(
                &l,
                BODY,
                p.ink2,
                t!(
                    "Сначала заполни рост, вес, возраст и цель.",
                    "Fill in your height, weight, age and goal first."
                ),
            ));
            return (body, col());
        };
        // The cells of a row side by side, equal as on the board; from text scale 1,2 each as wide as its words,
        // wrapping onto the next line when they do not fit (Б · Ж over У, Клетчатка over Вода) instead of
        // breaking a word.
        let large = l.large_text();
        let numbers = |cells: Vec<(&str, String, String)>| {
            row()
                .items_start()
                .when(large, |d| d.flex_wrap())
                .px(px(16.))
                .py(px(12.))
                .gap(px(10.))
                .children(cells.into_iter().map(|(t, v, s)| {
                    col()
                        .when(large, |d| d.flex_grow(1.))
                        .when(!large, |d| d.flex_1())
                        .min_w_0()
                        .gap(px(2.))
                        .child(text(&l, CAPTION, p.ink3, t.to_string()))
                        .child(text(&l, NUM_M, p.ink, v).whitespace_nowrap())
                        .child(text(&l, CAPTION, p.ink3, s))
                }))
        };
        let (head, result) = d.goal_line();
        let goal_line = {
            let s = format!("{head}{result}");
            let start = head.len();
            StyledText::new(s.clone()).with_highlights([(
                start..s.len(),
                HighlightStyle {
                    color: Some(p.ink),
                    font_weight: Some(gpui::FontWeight::MEDIUM),
                    ..Default::default()
                },
            )])
        };
        let formula = col()
            .mt(px(8.))
            .child(text(&l, CAPTION, p.ink2, d.bmr_line()))
            .child(l.role(div(), CAPTION).text_color(p.ink2).child(goal_line));
        let nav = self.env.nav.clone();
        let nav2 = self.env.nav.clone();
        let extra = rows(
            &l,
            vec![
                SRow::new("targets-manual", t!("Задать вручную", "Set manually"))
                    .icon(Ic::SquarePen)
                    .subtitle(t!(
                        "ккал и Б/Ж/У своими числами",
                        "kcal and macros, your own numbers"
                    ))
                    .chevron()
                    .mark("targets-manual")
                    .on_click(move |_, _, cx| {
                        nav.update(cx, |n, cx| n.open_sheet(Sheet::ManualTargets, cx))
                    }),
                SRow::new("targets-timezone", t!("Часовой пояс", "Time zone"))
                    .icon(Ic::Clock)
                    .subtitle(zone_label(&zone, today))
                    .chevron()
                    .mark("targets-timezone")
                    .on_click(move |_, _, cx| {
                        nav2.update(cx, |n, cx| n.open_sheet(Sheet::Timezone, cx))
                    }),
            ],
        )
        .mt(px(14.));
        // «2 100 ккал в день»: the number never breaks; with large text the words go under it.
        let norm = text(&l, NUM_HERO, p.ink, fmt::int(d.kcal))
            .flex_none()
            .whitespace_nowrap();
        let per_day = text(&l, H3, p.ink2, t!("ккал в день", "kcal a day"));
        let hero = if large {
            col().mt(px(2.)).child(norm).child(per_day)
        } else {
            row()
                .items_end()
                .gap(px(8.))
                .mt(px(2.))
                .child(norm)
                .child(per_day.mb(px(2.)))
        };
        let account = self.account.clone();
        let names = fmt::macro_names();
        let save_label = if onboarding {
            t!("Сохранить и начать", "Save and start")
        } else {
            t!("Сохранить", "Save")
        };
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(dateline(&l, t!("твоя норма", "your target")))
            .child(hero)
            .child(formula)
            .children((d.goal == Goal::LoseHard).then(|| {
                text(
                    &l,
                    CAPTION,
                    p.warn_ink,
                    t!(
                        "Не дольше 8\u{00A0}недель подряд.",
                        "No longer than 8\u{00A0}weeks in a row."
                    ),
                )
                .mt(px(8.))
            }))
            .child(
                group(&l)
                    .mt(px(16.))
                    .child(numbers(vec![
                        (names[0], fmt::grams(d.protein_g as f64), {
                            let g = fmt::grams(1.8);
                            tf!("{g} на кг", "{g} per kg")
                        }),
                        (names[1], fmt::grams(d.fat_g as f64), {
                            let share = fmt::percent(27.);
                            tf!("{share} ккал", "{share} of kcal")
                        }),
                        (
                            names[2],
                            fmt::grams(d.carbs_g as f64),
                            t!("остальное", "the rest").into(),
                        ),
                    ]))
                    .child(
                        numbers(vec![
                            (names[3], fmt::grams(d.fiber_g as f64), d.fiber_note()),
                            (t!("Вода", "Water"), fmt::liters(d.water_ml), d.water_note()),
                        ])
                        .border_t_1()
                        .border_color(p.line),
                    ),
            )
            .child(extra)
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    t!(
                        "Пересчитать можно в любой момент — в профиле.",
                        "You can recalculate any time in your profile."
                    ),
                )
                .mt(px(12.)),
            );
        let foot = bottom(cx, 20., 40.).child(
            Btn::new("targets-save", BtnKind::Primary, BtnSize::L)
                .label(save_label)
                .block()
                .busy(busy)
                .mark("targets-save")
                .on_click(move |_, _, cx| account.update(cx, |a, cx| a.save_profile(cx))),
        );
        (body, foot)
    }
}

impl Render for TargetsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let top = self.top_bar(&l, cx);
        let (body, foot) = match self.step {
            TargetsStep::About => self.about(cx),
            TargetsStep::Activity => self.activity(cx),
            TargetsStep::Result => self.result(cx),
        };
        screen_with("targets", &l, top, body, foot, cx)
    }
}

// ---------------------------------------------------------------- «Задать вручную»

/// The sheet of S12 «Задать вручную»: kcal and Б/Ж/У as the person's own numbers (`SetManualTargets`).
pub struct ManualSheet {
    account: Entity<AccountStore>,
    kcal: Entity<TextField>,
    protein: Entity<TextField>,
    fat: Entity<TextField>,
    carbs: Entity<TextField>,
    error: Option<&'static str>,
    _subs: Vec<Subscription>,
}

impl ManualSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let start: Option<Derived> = account.read(cx).wizard.derived();
        let start_targets = account.read(cx).targets;
        let pick = |d: Option<i64>, t: Option<i64>| d.or(t).map(|v| v.to_string());
        let field =
            |unit: &str, value: Option<String>, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut f = TextField::new("", KeyboardKind::Number, window, cx)
                        .with_unit(unit)
                        .with_height(52.);
                    if let Some(v) = value {
                        f.set_value(&v, window, cx);
                    }
                    f
                })
            };
        let kcal = field(
            fmt::units::kcal(),
            pick(start.map(|d| d.kcal), start_targets.map(|t| t.kcal)),
            window,
            cx,
        );
        let protein = field(
            fmt::units::g(),
            pick(
                start.map(|d| d.protein_g),
                start_targets.map(|t| t.protein_g),
            ),
            window,
            cx,
        );
        let fat = field(
            fmt::units::g(),
            pick(start.map(|d| d.fat_g), start_targets.map(|t| t.fat_g)),
            window,
            cx,
        );
        let carbs = field(
            fmt::units::g(),
            pick(start.map(|d| d.carbs_g), start_targets.map(|t| t.carbs_g)),
            window,
            cx,
        );
        let mut subs = vec![cx.observe(&account, |_, _, cx| cx.notify())];
        for f in [&kcal, &protein, &fat, &carbs] {
            // Typing takes the message away.
            subs.push(cx.subscribe(f, |this: &mut Self, f, ev: &FieldEvent, cx| {
                if matches!(ev, FieldEvent::Changed(_)) {
                    f.update(cx, |f, cx| f.set_note(FieldNote::None, cx));
                    if this.error.take().is_some() {
                        cx.notify();
                    }
                }
            }));
        }
        Self {
            account,
            kcal,
            protein,
            fat,
            carbs,
            error: None,
            _subs: subs,
        }
    }

    fn save(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let num = |f: &Entity<TextField>, cx: &App| parse_int(&f.read(cx).value(cx));
        let (k, p, f, c) = (
            num(&self.kcal, cx),
            num(&self.protein, cx),
            num(&self.fat, cx),
            num(&self.carbs, cx),
        );
        match (k, p, f, c) {
            (Some(k), Some(p), Some(f), Some(c))
                if (800..=6000).contains(&k) && p >= 0 && f >= 0 && c >= 0 =>
            {
                self.error = None;
                let t = ManualTargets {
                    kcal: k as i64,
                    protein_g: p as i64,
                    fat_g: f as i64,
                    carbs_g: c as i64,
                };
                self.account.update(cx, |a, cx| a.save_manual(t, cx));
            }
            _ => {
                self.error = Some(err_manual());
                // «Сохранить» stays in place while the fields scroll: the first wrong one comes to the person.
                let wrong = [
                    (&self.kcal, k.is_some_and(|k| (800..=6000).contains(&k))),
                    (&self.protein, p.is_some()),
                    (&self.fat, f.is_some()),
                    (&self.carbs, c.is_some()),
                ];
                let mut first = true;
                for (field, ok) in wrong {
                    if !ok {
                        field.update(cx, |f, cx| {
                            f.set_note(FieldNote::Error("".into()), cx);
                            if std::mem::take(&mut first) {
                                f.show(window, cx);
                            }
                        });
                    }
                }
            }
        }
        cx.notify();
    }
}

/// The message of the manual targets out of range (numbers as the formatter writes them: «6 000» with U+202F).
fn err_manual() -> &'static str {
    t!(
        "Калории — от 800 до 6\u{202F}000, Б/Ж/У — целые граммы.",
        "Calories from 800 to 6,000; protein, fat and carbs in whole grams."
    )
}

impl Render for ManualSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let busy = self.account.read(cx).is_busy(Busy::Profile);
        // Two by two as on the board; with large text one per line, so the number keeps clear of its unit.
        let large = l.large_text();
        let pair = |a: AnyElement, b: AnyElement| {
            if large {
                col().gap(px(14.)).child(a).child(b)
            } else {
                row().items_start().gap(px(12.)).child(a).child(b)
            }
        };
        let names = fmt::macro_names();
        // Each field with its e2e mark («manual-kcal»…).
        let field = |label: &str, f: &Entity<TextField>, mark: &str| {
            div()
                .flex_1()
                .min_w_0()
                .relative()
                .child(labelled(&l, label, f))
                .child(marks::mark(mark.to_string()))
                .into_any_element()
        };
        let body = col()
            .gap(px(14.))
            .child(pair(
                field(t!("Калории", "Calories"), &self.kcal, "manual-kcal"),
                field(names[0], &self.protein, "manual-protein"),
            ))
            .child(pair(
                field(names[1], &self.fat, "manual-fat"),
                field(names[2], &self.carbs, "manual-carbs"),
            ))
            .child(text(
                &l,
                CAPTION,
                p.ink3,
                t!(
                    "Мастер потом заменит ручные цифры",
                    "Running the wizard later replaces these numbers"
                ),
            ));
        // Why it did not go, right over the button: in view whatever the fields are scrolled to.
        let save = col()
            .gap(px(8.))
            .pt(px(14.))
            .pb(px(8.))
            .children(self.error.map(|m| text(&l, LABEL, p.bad_ink, m)))
            .child(
                Btn::new("manual-save", BtnKind::Primary, BtnSize::M)
                    .label(t!("Сохранить", "Save"))
                    .block()
                    .busy(busy)
                    .mark("manual-save")
                    .on_click(cx.listener(Self::save)),
            );
        pinned_sheet(&l, "manual-body", None, body, save, window, cx)
    }
}

// ---------------------------------------------------------------- «Часовой пояс»

/// The sheet of S12 «Часовой пояс»: «как на телефоне» or one of the bot's zones (`UpdateMe.timezone`).
pub struct TimezoneSheet {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl TimezoneSheet {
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

impl Render for TimezoneSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let (zone, phone, today) = {
            let a = self.account.read(cx);
            (a.me.zone.clone(), a.device.phone_zone.clone(), a.today)
        };
        let pick = |iana: Option<&'static str>| {
            let account = self.account.clone();
            let nav = self.env.nav.clone();
            let phone = phone.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                account.update(cx, |a, cx| a.set_timezone(iana, &phone, cx));
                nav.update(cx, |n, cx| n.close_sheet(cx));
            }
        };
        let n = ZONES.len() + 1;
        let mut list = vec![
            radio(
                &l,
                "timezone-phone",
                t!("Как на телефоне", "Same as the phone").into_any_element(),
                Some(format!("{}, {}", zone_city(&phone), zone_offset(&phone, today)).into()),
                zone.follows_phone,
                Ends::of(0, n),
                pick(None),
            )
            .into_any_element(),
        ];
        for (i, (iana, _)) in ZONES.iter().enumerate() {
            list.push(
                radio(
                    &l,
                    &format!("timezone-{i}"),
                    zone_city(iana).into_any_element(),
                    Some(zone_offset(iana, today).into()),
                    !zone.follows_phone && zone.iana == *iana,
                    Ends::of(i + 1, n),
                    pick(Some(iana)),
                )
                .into_any_element(),
            );
        }
        col().pb(px(8.)).child(
            div()
                .id("timezone-list")
                .max_h(px(520.))
                .overflow_y_scroll()
                .child(group(&l).children(list)),
        )
    }
}
