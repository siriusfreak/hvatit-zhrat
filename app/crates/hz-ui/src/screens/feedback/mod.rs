//! «Сообщить о проблеме», the admin's reports and the first-run tour (docs/app/ADR-0006-feedback-and-tour.md):
//!
//! | module | what |
//! |---|---|
//! | [`store`] | the draft, the shake's question, the reports, the tour's card |
//! | [`sheet`] | S46 the sheet |
//! | [`ask`] | S46b «Сообщить о проблеме?» after a shake |
//! | [`admin`] | S47 the list of reports, S47b one report, S35's row |
//! | [`tour`] | S48 the tour |
//! | [`capture`] | the screenshot (offscreen gpui, else the system's) |
//! | [`mock`] | the design's reports and states |

pub mod admin;
pub mod ask;
pub mod capture;
pub mod mock;
pub mod sheet;
pub mod store;
pub mod tour;

use gpui::App;

use crate::shell::{
    Env,
    routes::{Route, Sheet},
};

/// Settings «Сообщить о проблеме»: the sheet with a screenshot of the screen under Settings; on a server without
/// reports (or for a person not let in yet) the support contact instead.
pub fn open_from_settings(env: &Env, cx: &mut App) {
    let supported = env.stores.feedback.read(cx).supported;
    if !supported {
        env.stores.feedback.update(cx, |s, cx| s.contact(cx));
        return;
    }
    let under = env
        .nav
        .read(cx)
        .parent_of(&Route::Settings)
        .unwrap_or(Route::Today);
    env.stores.feedback.update(cx, |s, cx| {
        s.begin(hz_core::feedback::Source::Settings, under, None, cx)
    });
    // The screenshot of `under` is made by the backend (it owns the files); the sheet shows it when it is there.
    env.nav
        .update(cx, |n, cx| n.open_sheet(Sheet::Feedback, cx));
}
