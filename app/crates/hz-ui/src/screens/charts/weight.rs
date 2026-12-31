//! «Записать вес» (DESIGN.md §10 S26: «…» → «Записать вес»): a sheet over «Графики» with the stepper (0,1 kg,
//! from the last weigh-in) and whether the profile takes the new weight (`AddWeight(update_profile)`: the norm
//! is recomputed from it).

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col,
        controls::{Amount, amount_row, toggle},
        row, text,
    },
    design::{BODY, CAPTION, look},
    fmt,
    icons::Ic,
    screens::bank::stepper::{Repeat, Stepping, round_button, spin_value, stop_on_blur},
    shell::Env,
};

/// The weight a person can enter, kg.
const RANGE: (f64, f64) = (30., 300.);

pub struct WeightSheet {
    env: Env,
    kg: f64,
    update_profile: bool,
    repeat: Repeat,
    _subs: Vec<Subscription>,
}

impl WeightSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kg = env.stores.charts.read(cx).last_weight().unwrap_or(70.);
        Self {
            env,
            kg,
            update_profile: true,
            repeat: Repeat::default(),
            _subs: vec![stop_on_blur(window, cx)],
        }
    }
}

impl Stepping for WeightSheet {
    fn step(&mut self, sign: f64, times: f64, cx: &mut Context<Self>) {
        let kg = self.kg + sign * 0.1 * times;
        self.kg = ((kg * 10.).round() / 10.).clamp(RANGE.0, RANGE.1);
        cx.notify();
    }

    fn repeat(&mut self) -> &mut Repeat {
        &mut self.repeat
    }
}

impl Render for WeightSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (kg, update) = (self.kg, self.update_profile);
        let this = cx.entity();
        let save = {
            let (charts, nav) = (self.env.stores.charts.clone(), self.env.nav.clone());
            Btn::new("weight-save", BtnKind::Primary, BtnSize::L)
                .label(t!("Записать", "Log"))
                .block()
                .mark("weight-save")
                .on_click(move |_, _, cx| {
                    charts.update(cx, |c, cx| c.add_weight(kg, update, cx));
                    nav.update(cx, |n, cx| n.close_sheet(cx));
                })
        };
        let profile = toggle(
            &l,
            "weight-profile",
            t!("Обновить вес в профиле", "Update weight in profile"),
            update,
            false,
            move |_, _, cx| {
                this.update(cx, |s, cx| {
                    s.update_profile = !s.update_profile;
                    cx.notify();
                })
            },
        );
        col()
            .gap(px(14.))
            .child(
                amount_row(
                    round_button(&l, "weight-minus", Ic::Minus, t!("Меньше", "Less"), -1., cx),
                    spin_value(
                        div()
                            .id("weight-value")
                            .child(Amount::new(fmt::decimal(kg, 1)).unit(fmt::units::kg())),
                        fmt::kg(kg),
                        kg,
                        RANGE.0,
                        RANGE.1,
                        0.1,
                        cx,
                    ),
                    round_button(&l, "weight-plus", Ic::Plus, t!("Больше", "More"), 1., cx),
                )
                .pt(px(4.)),
            )
            .child(
                row()
                    .gap(px(12.))
                    .py(px(4.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(
                                &l,
                                BODY,
                                p.ink,
                                t!("Обновить вес в профиле", "Update weight in profile"),
                            ))
                            .child(text(
                                &l,
                                CAPTION,
                                p.ink3,
                                t!(
                                    "Норма пересчитается от нового веса.",
                                    "Your target will be recalculated from the new weight."
                                ),
                            )),
                    )
                    .child(
                        profile
                            .relative()
                            .child(crate::marks::mark("weight-profile")),
                    ),
            )
            .child(save)
    }
}
