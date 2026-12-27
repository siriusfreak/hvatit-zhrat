//! S37–S39 · Уведомления: previews of the app's own notification texts (the OS draws them, §11) (DESIGN.md §10).
//!
//! The screen's chrome over loading skeletons until its content is built from the spec.

use gpui::{Context, IntoElement, Render, Window};

use crate::{
    screens::Pending,
    shell::{
        Env,
        routes::{Route, SystemPreview},
    },
};

pub struct NotificationsPreview {
    frame: Pending,
    pub kind: SystemPreview,
}

impl NotificationsPreview {
    pub fn new(
        env: Env,
        kind: SystemPreview,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            frame: Pending::new(env, Route::System(kind)),
            kind,
        }
    }
}

impl Render for NotificationsPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frame.render(window, cx)
    }
}
