//! «Записать вес» (DESIGN.md §10 S26: «…» → «Записать вес»): a sheet over «Графики» with the stepper (0,1 kg,
//! from the last weigh-in) and whether the profile takes the new weight (`AddWeight(update_profile)`: the norm
//! is recomputed from it).

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, px,
};

use crate::{
    components::{Btn, BtnKind, BtnSize, col, controls::toggle, row, text},
    design::{BODY, CAPTION, LABEL, NUM_HERO, look},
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
                .label("Записать")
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
            "Обновить вес в профиле",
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
                row()
                    .justify_center()
                    .gap(px(16.))
                    .pt(px(4.))
                    .child(round_button(
                        &l,
                        "weight-minus",
                        Ic::Minus,
                        "Меньше",
                        -1.,
                        cx,
                    ))
                    .child(spin_value(
                        col()
                            .id("weight-value")
                            .w(px(140.))
                            .items_center()
                            .child(text(&l, NUM_HERO, p.ink, fmt::decimal(kg, 1)))
                            .child(text(&l, LABEL, p.ink2, "кг")),
                        fmt::kg(kg),
                        kg,
                        RANGE.0,
                        RANGE.1,
                        0.1,
                        cx,
                    ))
                    .child(round_button(&l, "weight-plus", Ic::Plus, "Больше", 1., cx)),
            )
            .child(
                row()
                    .gap(px(12.))
                    .py(px(4.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(&l, BODY, p.ink, "Обновить вес в профиле"))
                            .child(text(
                                &l,
                                CAPTION,
                                p.ink3,
                                "Норма пересчитается от нового веса.",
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
