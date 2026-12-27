//! S08 · Здоровье — `/onboarding/health` (step 4) (DESIGN.md §10).
//!
//! The app icon ↔ the Health icon; what goes there (food with its macros, water) and what comes from there
//! (weight, workouts, steps and active energy), in two columns; workouts repay the bank's debt by themselves (85 %
//! of active energy), steps are only shown. «Подключить Здоровье» asks `health.request` for every scope (the
//! system shows a switch per permission); on an Android without Health Connect the button installs it.

use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};

use crate::{
    components::{Btn, BtnKind, BtnSize, col, overline, row, surface::card, text},
    design::{BODY, H1, look, sh2},
    icons::{Ic, icon},
    screens::{
        onboarding::{
            flow,
            kit::{
                self, Brand, app_icon, bottom, brand_tile, centred, dots, note, promise, screen,
                top,
            },
        },
        settings::account::{AccountEvent, AccountStore, Busy, HealthAvail, Step},
    },
    shell::{Env, routes::Route},
};

pub struct HealthScreen {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl HealthScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if *ev == AccountEvent::HealthAnswered {
                    this.next(cx);
                }
            }),
        ];
        Self {
            env,
            account,
            _subs: subs,
        }
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        if flow::onboarding(&self.env, cx) {
            flow::advance(&self.env, Step::Health, cx);
        } else {
            self.env.nav.update(cx, |n, cx| {
                n.back(cx);
            });
        }
    }
}

impl Render for HealthScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (busy, avail) = {
            let a = self.account.read(cx);
            (a.is_busy(Busy::Health), a.device.health)
        };
        let onboarding = flow::onboarding(&self.env, cx);
        let top_bar = top(
            &l,
            kit::back(&self.env, &Route::Health, cx),
            "",
            onboarding.then(|| dots(&l, Step::Health)),
        );
        let icons = row()
            .justify_center()
            .gap(px(14.))
            .pt(px(8.))
            .pb(px(4.))
            .child(
                div()
                    .rounded(px(16.))
                    .shadow(sh2(&p))
                    .child(app_icon(64., 16.)),
            )
            .child(
                col()
                    .gap(px(2.))
                    .child(icon(Ic::ArrowRight, 18., p.ink3))
                    .child(icon(Ic::ArrowLeft, 18., p.ink3)),
            )
            .child(div().rounded(px(16.)).shadow(sh2(&p)).child(brand_tile(
                Brand::Health,
                64.,
                16.,
            )));
        let large = l.large_text();
        let column = |title: &str, lines: &[&str]| {
            col()
                .when(!large, |d| d.flex_1())
                .min_w_0()
                .gap(px(6.))
                .child(overline(&l, title))
                .children(lines.iter().map(|s| text(&l, BODY, p.ink, s.to_string())))
        };
        // Two columns with a hairline between them as on the board; with large text one under the other, so
        // neither overline is cut and «Б/Ж/У» stays whole.
        let both = card(&l)
            .when(!large, |d| d.flex_row())
            .mt(px(16.))
            .px(px(16.))
            .py(px(14.))
            .gap(px(if large { 12. } else { 16. }))
            .child(column(
                "запишу туда",
                &["Еду: ккал, Б/Ж/У, клетчатку", "Воду"],
            ))
            .child(if large {
                div().h(px(1.)).w_full().flex_none().bg(p.line)
            } else {
                div().w(px(1.)).flex_none().bg(p.line)
            })
            .child(column(
                "возьму оттуда",
                &["Вес", "Тренировки", "Шаги и активную энергию"],
            ));
        let account = self.account.clone();
        let label = if avail == HealthAvail::NeedsInstall {
            "Установить Health Connect"
        } else {
            "Подключить Здоровье"
        };
        let later = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.next(cx));
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(icons)
            .child(text(&l, H1, p.ink, "Подружимся со Здоровьем").mt(px(18.)))
            .child(both)
            .child(
                col()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(promise(
                        &l,
                        Ic::PiggyBank,
                        "Тренировки гасят долг в банке сами",
                        Some("засчитываю 85\u{00A0}% активной энергии"),
                    ))
                    .child(promise(
                        &l,
                        Ic::Footprints,
                        "Шаги — только показать",
                        Some(
                            "норму движение не поднимает: обычная активность уже в ней, но в расчёт веса войдёт",
                        ),
                    )),
            )
            .child(
                bottom(cx, 20., 40.)
                    .child(
                        Btn::new("health-connect", BtnKind::Primary, BtnSize::L)
                            .label(label)
                            .block()
                            .busy(busy)
                            .mark("health-connect")
                            .on_click(move |_, _, cx| {
                                account.update(cx, |a, cx| a.request_health(cx))
                            }),
                    )
                    .child(centred(
                        Btn::new("health-later", BtnKind::Tertiary, BtnSize::M)
                            .label("Не сейчас")
                            .mark("health-later")
                            .on_click(later),
                    ))
                    .child(note(
                        &l,
                        "В окне системы каждое разрешение — свой переключатель. На Android — Health Connect.",
                    )),
            );
        screen("health", &l, top_bar, body, cx)
    }
}
