//! S46b · «Сообщить о проблеме?» — the card-dialog after a shake (ADR-0006 §9): the shell draws it over whatever
//! is on screen. «Сообщить» opens S46 with the screenshot made before the question, «Отмена» closes it, «Не
//! спрашивать при встряхивании» turns the setting off.

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use crate::{
    components::{Btn, BtnKind, BtnSize, col, overlay::scrim, text},
    design::{CAPTION, H3, Look, R_CARD, sh2},
    icons::{Ic, icon},
    marks,
    shell::Env,
};

/// The question when one is asked now.
pub fn overlay(env: &Env, l: &Look, cx: &App) -> Option<AnyElement> {
    let store = env.stores.feedback.read(cx);
    store.asking.as_ref()?;
    let p = l.p;
    let (s1, s2, s3, s4) = (
        env.stores.feedback.clone(),
        env.stores.feedback.clone(),
        env.stores.feedback.clone(),
        env.stores.feedback.clone(),
    );
    let nav = env.nav.clone();
    let screen = {
        let gate = env.stores.session.read(cx).gate;
        nav.read(cx).current(gate)
    };
    let card = col()
        .id("feedback-ask")
        .w_full()
        .max_w(px(340.))
        .p(px(20.))
        .gap(px(8.))
        .items_center()
        .rounded(px(R_CARD))
        .bg(p.surface_raised)
        .shadow(sh2(&p))
        .role(Role::AlertDialog)
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(icon(Ic::MessageCircle, 28., p.accent_ink))
        .child(
            text(
                l,
                H3,
                p.ink,
                t!("Сообщить о проблеме?", "Report a problem?"),
            )
            .text_center()
            .pt(px(4.)),
        )
        .child(
            text(
                l,
                CAPTION,
                p.ink2,
                t!(
                    "Сделал снимок экрана — приложу его, если захочешь.",
                    "I took a screenshot — I'll attach it if you want."
                ),
            )
            .text_center(),
        )
        .child(
            col()
                .w_full()
                .gap(px(4.))
                .pt(px(12.))
                .child(
                    Btn::new("feedback-ask-yes", BtnKind::Primary, BtnSize::M)
                        .label(t!("Сообщить", "Report"))
                        .block()
                        .mark("S46b-report")
                        .on_click(move |_, _, cx| {
                            let screen = screen.clone();
                            s1.update(cx, |s, cx| s.accept_ask(screen, cx))
                        }),
                )
                .child(
                    Btn::new("feedback-ask-no", BtnKind::Tertiary, BtnSize::M)
                        .label(t!("Отмена", "Cancel"))
                        .block()
                        .mark("S46b-cancel")
                        .on_click(move |_, _, cx| s2.update(cx, |s, cx| s.dismiss_ask(cx))),
                )
                .child(
                    div()
                        .id("feedback-ask-never")
                        .relative()
                        .min_h(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .role(Role::Button)
                        .child(
                            text(
                                l,
                                CAPTION.sized(14., 18.),
                                p.ink3,
                                t!("Не спрашивать при встряхивании", "Don't ask when I shake"),
                            )
                            .text_center(),
                        )
                        .child(marks::mark("S46b-never"))
                        .on_click(move |_, _, cx| s3.update(cx, |s, cx| s.never_ask(cx))),
                ),
        );
    Some(
        div()
            .absolute()
            .inset_0()
            .child(scrim(l, move |_, _, cx| {
                s4.update(cx, |s, cx| s.dismiss_ask(cx))
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(28.))
                    .child(card),
            )
            .into_any_element(),
    )
}
