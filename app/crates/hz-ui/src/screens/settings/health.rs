//! Settings → Здоровье (DESIGN.md §10 S32): what goes to Apple Health / Health Connect (food with its macros,
//! water) and what comes from it (weight, workouts, steps and active energy), one switch each, and «Брать вес из
//! Здоровья» (`Profile.weight_from_health`). Switching something on asks the system for that permission
//! (`health.request`); workouts repay the bank's debt by themselves, steps are only shown.

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use hz_core::storage::HealthSettings;

use crate::{
    components::{col, controls::toggle, text},
    design::{CAPTION, H1, Look, look},
    icons::Ic,
    marks,
    screens::{
        onboarding::kit::{
            self, SRow, back_action, back_label, list_end, rows, screen, sectioned, top,
        },
        settings::account::{AccountStore, HealthAvail},
    },
    shell::{Env, routes::Route},
};

pub struct HealthSettingsScreen {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl HealthSettingsScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![cx.observe(&account, |_, _, cx| cx.notify())];
        Self {
            env,
            account,
            _subs: subs,
        }
    }

    /// A switch of one scope.
    fn switch(
        &self,
        l: &Look,
        id: &str,
        label: &str,
        on: bool,
        disabled: bool,
        edit: fn(&mut HealthSettings, &mut bool, bool),
    ) -> AnyElement {
        let account = self.account.clone();
        div()
            .relative()
            .child(toggle(
                l,
                format!("{id}-toggle"),
                label.to_string(),
                on,
                disabled,
                move |_, _, cx| {
                    account.update(cx, |a, cx| {
                        let mut h = a.settings.health.clone();
                        let mut weight = a.profile.weight_from_health;
                        edit(&mut h, &mut weight, !on);
                        a.set_health(h, weight, cx)
                    })
                },
            ))
            .child(marks::mark(id.to_string()))
            .into_any_element()
    }
}

impl Render for HealthSettingsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (h, weight, avail) = {
            let a = self.account.read(cx);
            (
                a.settings.health.clone(),
                a.profile.weight_from_health,
                a.device.health,
            )
        };
        let off = avail != HealthAvail::Available;
        let to = rows(
            &l,
            vec![
                SRow::new("health-meals", t!("Еда", "Food"))
                    .icon(Ic::Utensils)
                    .subtitle(t!(
                        "ккал, Б/Ж/У, клетчатка — каждый приём",
                        "kcal, protein, fat, carbs, fiber: every meal",
                    ))
                    .trailing(self.switch(
                        &l,
                        "health-meals",
                        t!("Еда в Здоровье", "Food to Health"),
                        h.write_meals,
                        off,
                        |h, _, on| h.write_meals = on,
                    )),
                SRow::new("health-water", t!("Вода", "Water"))
                    .icon(Ic::GlassWater)
                    .trailing(self.switch(
                        &l,
                        "health-water",
                        t!("Вода в Здоровье", "Water to Health"),
                        h.write_water,
                        off,
                        |h, _, on| h.write_water = on,
                    )),
            ],
        );
        let from = rows(
            &l,
            vec![
                SRow::new("health-weight", t!("Вес", "Weight"))
                    .icon(Ic::Scale)
                    .trailing(self.switch(
                        &l,
                        "health-weight",
                        t!("Вес из Здоровья", "Weight from Health"),
                        h.read_weight,
                        off,
                        |h, w, on| {
                            h.read_weight = on;
                            if !on {
                                *w = false;
                            }
                        },
                    )),
                SRow::new("health-workouts", t!("Тренировки", "Workouts"))
                    .icon(Ic::Activity)
                    .subtitle(t!(
                        "гасят долг в банке сами: 85\u{00A0}% активной энергии",
                        "pay off bank debt automatically: 85% of active energy",
                    ))
                    .trailing(self.switch(
                        &l,
                        "health-workouts",
                        t!("Тренировки из Здоровья", "Workouts from Health"),
                        h.read_workouts,
                        off,
                        |h, _, on| h.read_workouts = on,
                    )),
                SRow::new(
                    "health-activity",
                    t!("Шаги и активная энергия", "Steps and active energy"),
                )
                .icon(Ic::Footprints)
                .subtitle(t!(
                    "только показать: норму движение не поднимает",
                    "display only: activity doesn't raise your target",
                ))
                .trailing(self.switch(
                    &l,
                    "health-activity",
                    t!("Шаги из Здоровья", "Steps from Health"),
                    h.read_activity,
                    off,
                    |h, _, on| h.read_activity = on,
                )),
            ],
        );
        let weight_row = rows(
            &l,
            vec![
                SRow::new(
                    "health-profile-weight",
                    t!("Брать вес из Здоровья", "Take weight from Health"),
                )
                .icon(Ic::HeartPulse)
                .subtitle(t!(
                    "норма пересчитается сама после взвешивания",
                    "your target updates itself after a weigh-in",
                ))
                .trailing(self.switch(
                    &l,
                    "health-profile-weight",
                    t!("Брать вес из Здоровья", "Take weight from Health"),
                    weight,
                    off || !h.read_weight,
                    |_, w, on| *w = on,
                )),
            ],
        );
        let body = col()
            .px(px(16.))
            .pb(px(list_end(cx, 40.)))
            .gap(px(8.))
            .child(
                text(&l, H1, p.ink, Route::HealthSettings.title())
                    .px(px(4.))
                    .pb(px(4.)),
            )
            .child(sectioned(&l, t!("запишу туда", "To Health"), None, to))
            .child(sectioned(
                &l,
                t!("возьму оттуда", "From Health"),
                None,
                from,
            ))
            .child(div().pt(px(6.)).child(weight_row))
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    kit::health_words(self.account.read(cx).device.os, !off),
                )
                .px(px(4.)),
            );
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::HealthSettings, cx),
                back_action(&self.env),
            )),
            "",
            None,
        );
        screen("health-settings", &l, top_bar, body, cx)
    }
}
