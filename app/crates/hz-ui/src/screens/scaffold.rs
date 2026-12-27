//! The frame of a screen whose content is still being built: its real chrome (header of a tab root, top bar
//! with «‹ <parent>» of a pushed screen, the sheet title) over loading skeletons, so navigation, the gallery and
//! the e2e harness can reach every route of S01–S40 today.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, IntoElement, ParentElement as _, Styled as _, Window, div, px,
};

use crate::{
    components::{
        chrome::{header, top_bar},
        col,
        surface::{card, skeleton_card, skeleton_line},
        text,
    },
    design::{H1, Look, look},
    shell::{
        Env,
        routes::{Route, Sheet},
    },
};

/// A screen of `route` with its chrome and skeletons.
pub struct Pending {
    env: Env,
    route: Route,
}

impl Pending {
    pub fn new(env: Env, route: Route) -> Self {
        Self { env, route }
    }

    pub fn render(&self, _window: &mut Window, cx: &mut App) -> AnyElement {
        let l = look(cx);
        let p = l.p;
        let tab_root = self.route.tab().is_some();
        let gate = matches!(
            self.route,
            Route::Login
                | Route::AccessPending
                | Route::AccessBlocked
                | Route::Consent
                | Route::Splash
                | Route::System(_)
        );
        let mut page = col().size_full().bg(p.bg);
        if self.route.full_bleed() {
            // Full-bleed screens get no top inset from the shell: their chrome starts under the status bar.
            page = page.pt(px(crate::platform::insets(cx).top));
        }
        if tab_root {
            page = page.child(header(&l, self.route.title(), None, None));
        } else if gate {
            page = page
                .child(div().h(px(44.)))
                .child(text(&l, H1, p.ink, self.route.title()).px(px(20.)));
        } else {
            let nav = self.env.nav.clone();
            let back: crate::components::Action = Rc::new(move |_, cx| {
                nav.update(cx, |n, cx| {
                    n.back(cx);
                });
            });
            page = page
                .child(top_bar(
                    &l,
                    Some((self.route.back_label().into(), back)),
                    "",
                    None,
                ))
                .child(
                    text(&l, H1, p.ink, self.route.title())
                        .px(px(20.))
                        .pt(px(8.)),
                );
        }
        page.child(skeletons(&l, &format!("{:?}", self.route)))
            .into_any_element()
    }
}

fn skeletons(l: &Look, key: &str) -> gpui::Div {
    col()
        .gap(px(10.))
        .px(px(16.))
        .pt(px(18.))
        .child(skeleton_card(l, &format!("{key}-1")))
        .child(skeleton_card(l, &format!("{key}-2")))
        .child(
            card(l)
                .p(px(16.))
                .gap(px(10.))
                .child(skeleton_line(
                    l,
                    ElementId::Name(format!("{key}-l1").into()),
                    0.9,
                    12.,
                ))
                .child(skeleton_line(
                    l,
                    ElementId::Name(format!("{key}-l2").into()),
                    0.6,
                    12.,
                ))
                .child(skeleton_line(
                    l,
                    ElementId::Name(format!("{key}-l3").into()),
                    0.75,
                    12.,
                )),
        )
}

/// The content of a sheet still being built: skeleton lines under the shell's sheet title.
pub struct PendingSheet {
    sheet: Sheet,
}

impl PendingSheet {
    pub fn new(sheet: Sheet) -> Self {
        Self { sheet }
    }

    pub fn render(&self, _window: &mut Window, cx: &mut App) -> AnyElement {
        let l = look(cx);
        let key = format!("{:?}", self.sheet);
        col()
            .gap(px(12.))
            .pb(px(8.))
            .child(skeleton_card(&l, &format!("{key}-1")))
            .child(skeleton_card(&l, &format!("{key}-2")))
            .into_any_element()
    }
}
