//! The onboarding's order (DESIGN.md §2): S03 consent → S04 Telegram → S05/S07 photos → S08 Health → S09
//! notifications → S10–S12 targets, each skippable and remembered on the device. A screen calls [`advance`] when
//! its step is behind (done or skipped): the next step's screen is pushed over the previous ones (so «Назад» goes
//! back a step), and after the last one the app opens on «Сегодня».

use gpui::App;

use crate::{
    screens::settings::account::Step,
    shell::{
        Env,
        routes::{Route, Tab},
    },
    stores::Gate,
};

/// `step` is behind: show the next one, or the app.
pub fn advance(env: &Env, step: Step, cx: &mut App) {
    let gate = env.stores.session.read(cx).gate;
    let (next, device) = env.stores.account.update(cx, |a, cx| {
        let next = a.complete(step, cx);
        (next, a.device.clone())
    });
    match gate {
        // The route guard shows the next gate (a key opened the access, the consent is behind): nothing of the
        // pushed screens must stay under it.
        Gate::Pending | Gate::Blocked => env.nav.update(cx, |n, cx| {
            n.back(cx);
        }),
        // Pushed now, shown the moment the guard lets the person in.
        _ => match next {
            Some(s) => {
                let route = s.route(&device);
                env.nav.update(cx, |n, cx| n.push(route, cx));
            }
            None => {
                env.nav.update(cx, |n, cx| n.select(Tab::Today, cx));
                // The tour, once per device and version (ADR-0006 §8.1).
                crate::screens::feedback::tour::maybe_show(env, cx);
            }
        },
    }
}

/// `me` is the screen the person sees: an answer that comes after they went on moves nothing.
pub fn on_top(env: &Env, me: &Route, cx: &App) -> bool {
    env.nav.read(cx).stack().last() == Some(me)
}

/// Whether the onboarding runs: its screens show the step dots and go on to the next step; outside it the same
/// screens belong to Settings and return there.
pub fn onboarding(env: &Env, cx: &App) -> bool {
    env.stores.account.read(cx).onboarding.active
}
