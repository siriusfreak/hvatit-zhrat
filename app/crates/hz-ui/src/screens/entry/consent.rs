//! S03 · Согласие на ИИ — `/onboarding/consent` (step 1 of 6; also Settings → «Согласие на ИИ») (DESIGN.md §10).
//!
//! App Store 5.1.2(i), ADR A16, ADR-0002 O5: nothing is uploaded before it (`REASON_CONSENT_REQUIRED`). A 56 tile
//! with `scan-eye`, what goes to this server and through it to its AI (the server's name in the sentence; the AI as
//! the server says it, `ai_provider`, on a line under the list — the backend's phrases are nominative, «OpenAI-
//! совместимая модель (…)», so they never sit inside the sentence; Anthropic's name, as on the official server, does)
//! and who answers for the data (`operator_name`), what stays on the phone, the server's privacy policy (an
//! `https://` page only, hidden when there is none), «Согласен» (`SetConsent(ai_photos=true)`) or «Не сейчас»
//! (limited mode: water, weight and movement). Opened from Settings it names the parent and, while the consent is
//! given, offers «Отозвать согласие» (`SetConsent(false)`: uploads stop).

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::{
    components::surface::ringed,
    components::{Btn, BtnKind, BtnSize, col, row, text},
    design::{BODY, CAPTION, CAPTION_M, H1, look},
    icons::{Ic, icon},
    marks,
    screens::{
        onboarding::{
            flow,
            kit::{
                self, back_action, back_label, bottom, centred, dots, note_at, promise,
                screen_with, top,
            },
        },
        settings::account::{AccountEvent, AccountStore, Busy, Step},
    },
    shell::{Env, routes::Route},
};

pub fn without() -> &'static str {
    t!(
        "Без согласия ИИ не видит ни фото, ни текстов: останутся вода, вес и движение.",
        "Without consent the AI sees no photos or texts. You can still log water, weight and activity."
    )
}

/// The link to the server's privacy policy (who keeps what, and the AI provider's terms).
pub fn policy() -> &'static str {
    t!(
        "Кто и как хранит данные — в политике сервера",
        "Who keeps your data: the server's privacy policy"
    )
}

pub struct ConsentScreen {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl ConsentScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if let AccountEvent::ConsentSaved { .. } = ev {
                    if flow::onboarding(&this.env, cx) {
                        flow::advance(&this.env, Step::Consent, cx);
                    } else {
                        // From Settings: back to it with the new state.
                        this.env.nav.update(cx, |n, cx| {
                            n.back(cx);
                        });
                    }
                }
            }),
        ];
        Self {
            env,
            account,
            _subs: subs,
        }
    }
}

impl Render for ConsentScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (given, busy, privacy) = {
            let a = self.account.read(cx);
            (
                a.me.ai_consent,
                a.is_busy(Busy::Consent),
                a.device.privacy_url.clone(),
            )
        };
        let server = self.env.stores.session.read(cx).server.clone();
        let onboarding = flow::onboarding(&self.env, cx);
        let top_bar = if onboarding {
            top(&l, None, "", Some(dots(&l, Step::Consent)))
        } else {
            top(
                &l,
                Some((
                    back_label(&self.env, &Route::Consent, cx),
                    back_action(&self.env),
                )),
                "",
                None,
            )
        };

        let account = self.account.clone();
        let has_policy = !privacy.is_empty();
        // The link wraps inside the page (large text); the chevron stays at the end of its last line.
        let policy = div()
            .id("consent-policy")
            .relative()
            .flex()
            .items_center()
            .min_w_0()
            // A 44 hit area without moving the line: 13 of padding taken back by the margins (16 above it).
            .py(px(13.))
            .my(px(-13.))
            .mt(px(16. - 13.))
            .cursor_pointer()
            .role(Role::Link)
            .aria_label(policy())
            .child(
                row()
                    .min_w_0()
                    .items_end()
                    .gap(px(4.))
                    .child(text(&l, CAPTION_M, p.accent_ink, policy()))
                    .child(div().flex_none().pb(px(1.)).child(icon(
                        Ic::ChevronRight,
                        16.,
                        p.accent_ink,
                    ))),
            )
            .child(marks::mark("consent-policy"))
            .on_click(move |_, _, cx| account.update(cx, |a, cx| a.open_url(&privacy, cx)));

        // Who recognises (when the sentence does not name it) and who answers for the data, as the server says.
        let (provider, operator) = (server.provider_line(), server.operator_line());
        let facts = (provider.is_some() || operator.is_some()).then(|| {
            col()
                .gap(px(6.))
                .mt(px(16.))
                .children(provider.map(|t| {
                    text(&l, CAPTION, p.ink2, t)
                        .relative()
                        .child(marks::mark("consent-provider"))
                }))
                .children(operator.map(|o| {
                    text(&l, CAPTION, p.ink3, o)
                        .relative()
                        .child(marks::mark("consent-operator"))
                }))
        });

        let mut foot = bottom(cx, 20., 40.);
        let account = self.account.clone();
        if onboarding || !given {
            foot = foot.child(
                Btn::new("consent-agree", BtnKind::Primary, BtnSize::L)
                    .label(t!("Согласен", "I agree"))
                    .block()
                    .busy(busy)
                    .mark("consent-agree")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.set_consent(true, cx))),
            );
            if onboarding {
                let env = self.env.clone();
                let account = self.account.clone();
                foot = foot.child(centred(
                    Btn::new("consent-later", BtnKind::Tertiary, BtnSize::M)
                        .label(t!("Не сейчас", "Not now"))
                        .mark("consent-later")
                        .on_click(move |_, _, cx| {
                            // «Не сейчас» is no consent: a consent given earlier in this onboarding is taken back.
                            if account.read(cx).me.ai_consent {
                                account.update(cx, |a, cx| a.set_consent(false, cx));
                            } else {
                                flow::advance(&env, Step::Consent, cx);
                            }
                        }),
                ));
            }
        } else {
            foot = foot.child(
                Btn::new("consent-revoke", BtnKind::Secondary, BtnSize::L)
                    .label(t!("Отозвать согласие", "Withdraw consent"))
                    .block()
                    .busy(busy)
                    .mark("consent-revoke")
                    .on_click(move |_, _, cx| account.update(cx, |a, cx| a.set_consent(false, cx))),
            );
        }
        foot = foot.children(note_at(&l, without(), true));

        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(12.))
            .child(
                // The rim lies outside its box.
                div().p(px(4.5)).child(ringed(
                    &l,
                    60.,
                    p.accent_tint,
                    icon(Ic::ScanEye, 28., p.accent_ink),
                )),
            )
            .child(
                text(
                    &l,
                    H1,
                    p.ink,
                    t!("Еду распознаёт ИИ", "AI recognizes your food"),
                )
                .mt(px(18.)),
            )
            .child(text(&l, BODY, p.ink2, server.consent_lead()).mt(px(8.)))
            .child(
                col()
                    .gap(px(14.))
                    .mt(px(18.))
                    .child(promise(
                        &l,
                        Ic::Camera,
                        t!(
                            "Фото еды, чеков и весов",
                            "Photos of food, receipts and scales"
                        ),
                        Some(t!(
                            "только те, что телефон сам узнал как еду, чек или весы",
                            "only those the phone itself recognized as food, a receipt or a scale"
                        )),
                    ))
                    .child(promise(
                        &l,
                        Ic::MessageCircle,
                        t!(
                            "Твои тексты и расшифровки голосовых",
                            "Your texts and voice transcripts"
                        ),
                        Some(t!(
                            "поправки, ответы на вопросы, «два яйца и тост»",
                            "corrections, answers to questions, “two eggs and toast”"
                        )),
                    ))
                    .child(promise(
                        &l,
                        Ic::Lock,
                        t!("Больше ничего", "Nothing else"),
                        Some(t!(
                            "остальные фото, контакты и место остаются на телефоне",
                            "other photos, contacts and location stay on the phone"
                        )),
                    )),
            )
            .children(facts)
            .children(has_policy.then_some(policy))
            .children(note_at(&l, without(), false).map(|n| n.mt(px(20.))));
        screen_with("consent", &l, top_bar, body, foot, cx)
    }
}
