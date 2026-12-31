//! S19 · Что добавим? — the sheet over the current tab (DESIGN.md §10 S19).
//!
//! `H2` «Что добавим?» and the close button; four round buttons (camera, gallery, text, voice); two rows, «Повторить:
//! как вчера утром» (the latest meal of this kind) and «Чек из магазина»; the water row with the person's containers and «Другое», without containers +250 / +330 / +500 мл;
//! the footer «Фото еды из галереи и так найдутся сами.» (the `play` flavor: «Поделиться…»). Without AI consent the
//! banner «ИИ не видит фото · Согласиться» comes first. Every action closes the sheet; what goes to the AI
//! ends with «Отправил — черновик появится в «Нашлось»».

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use super::parts::{HeaderEnd, sheet_header};
use crate::{
    components::surface::ringed,
    components::{
        Action, Btn, BtnKind, BtnSize, col, row,
        surface::{BannerKind, banner},
        text,
    },
    design::{BODY, BODY_M, CAPTION, LABEL, Look, R_CARD, look},
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    marks,
    shell::{
        Env,
        routes::{Route, Sheet},
    },
    stores::{InboxBanner, Intent},
};

pub struct AddSheet {
    env: Env,
    _subs: Vec<Subscription>,
}

impl AddSheet {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&env.stores.capture, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.inbox, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.containers, |_, _, cx| cx.notify()),
        ];
        Self { env, _subs: subs }
    }

    /// Closes the sheet, then runs `f`.
    fn then(
        &self,
        f: impl Fn(&Env, &mut App) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let env = self.env.clone();
        move |_, _, cx| {
            env.nav.update(cx, |n, cx| n.close_sheet(cx));
            f(&env, cx);
        }
    }
}

/// One of the four ways in: a round button in the enamel rim, the title in `BODY_M` and the hint in `CAPTION`
/// `ink3` centred under it, no box. The camera is the one filled with `accent`; the others are `accent_tint`. From
/// text scale 1,2 and on narrow phones (`wide`) each takes a line of its own, the words beside the button, so
/// «Сфотографировать» keeps its line.
fn way(
    l: &Look,
    wide: bool,
    id: &'static str,
    ic: Ic,
    title: &str,
    hint: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let (fill, ink) = if ic == Ic::Camera {
        (p.accent, p.accent_on)
    } else {
        (p.accent_tint, p.accent_ink)
    };
    let size = if wide { 48. } else { 68. };
    let words = col()
        .min_w_0()
        .child(text(l, BODY_M, p.ink, title.to_string()))
        .child(text(l, CAPTION, p.ink3, hint.to_string()));
    let button = ringed(l, size, fill, icon(ic, (size * 0.4).round(), ink));
    let shape = if wide {
        row()
            .gap(px(16.))
            .pl(px(8.))
            .py(px(9.))
            .child(button)
            .child(words.flex_1())
    } else {
        col()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(12.))
            .pt(px(8.))
            .pb(px(6.))
            .child(button)
            .child(words.w_full().text_center())
    };
    shape
        .id(id)
        .relative()
        .rounded(px(R_CARD))
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Button)
        .aria_label(format!("{title}: {hint}"))
        .child(marks::mark(id))
        .on_click(on_click)
}

/// A row under them: min 60, padding 8 4, gap 14; icon 20 in `icon_colour`, title 15/20, the hint, a chevron.
/// The caller draws the hairline above a row that is not the first.
fn group_row(
    l: &Look,
    id: &'static str,
    (ic, icon_colour): (Ic, gpui::Hsla),
    title: String,
    hint: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    row()
        .id(id)
        .relative()
        .min_h(px(60.))
        .px(px(4.))
        .py(px(8.))
        .gap(px(14.))
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Button)
        .aria_label(format!("{title}: {hint}"))
        .child(icon(ic, 20., icon_colour))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, BODY.sized(15., 20.), p.ink, title))
                .child(text(l, CAPTION, p.ink3, hint)),
        )
        .child(icon(Ic::ChevronRight, 18., p.ink3))
        .child(marks::mark(id))
        .on_click(on_click)
}

impl AddSheet {
    /// A container of S19's water row: Water S with its thumbnail 30 and «+750 мл» (the name in a11y and the toast).
    fn container_button(&self, l: &Look, c: &hz_core::containers::Container) -> gpui::AnyElement {
        use crate::screens::water::list::{amount_action, long_press, on_secondary, thumb};
        let p = l.p;
        let name = format!("S19-container-{}", c.id);
        let (env, c2) = (self.env.clone(), c.clone());
        let amount = amount_action(&self.env, c);
        let b = l
            .role(row(), LABEL)
            .id(ElementId::Name(name.clone().into()))
            .relative()
            .flex_none()
            .h(px(40.))
            .pl(px(5.))
            .pr(px(14.))
            .gap(px(7.))
            .rounded(px(20.))
            .bg(p.water_tint)
            .text_color(p.water_ink)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label({
                let (n, ml) = (c.name.clone(), fmt::ml(c.volume_ml as i64));
                tf!("Добавить {n}, {ml}", "Add {n}, {ml}")
            })
            .child(thumb(l, c, 30.))
            .child(
                div()
                    .whitespace_nowrap()
                    .child(format!("+{}", fmt::ml(c.volume_ml as i64))),
            )
            .child(long_press(amount.clone()))
            .child(marks::mark(name))
            .on_click(move |_, _, cx| {
                if env.stores.containers.update(cx, |s, _| s.just_held()) {
                    return;
                }
                env.nav.update(cx, |n, cx| n.close_sheet(cx));
                env.stores
                    .containers
                    .update(cx, |s, cx| s.pour(&c2, 1., cx));
            });
        on_secondary(b, amount).into_any_element()
    }
}

impl Render for AddSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let capture = self.env.stores.capture.read(cx);
        let repeat = capture.repeat.clone();
        let play = capture.play_flavor;
        let no_consent = self
            .env
            .stores
            .inbox
            .read(cx)
            .banners
            .contains(&InboxBanner::NoConsent);
        let nav = self.env.nav.clone();
        let close: Action = Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)));

        let mut sheet = col().child(sheet_header(
            &l,
            "S19",
            Sheet::Add.title(),
            HeaderEnd::Close(close),
            12.,
        ));
        if no_consent {
            let nav = self.env.nav.clone();
            sheet = sheet.child(div().pb(px(10.)).child(banner(
                &l,
                "S19-consent",
                BannerKind::Attention,
                Ic::ScanEye,
                Some(t!("ИИ не видит фото", "AI can't see photos")),
                t!(
                    "Нет согласия: снимки ждут на телефоне и не уходят.",
                    "No consent yet: photos stay on your phone."
                ),
                Some((
                    t!("Согласиться", "Agree"),
                    Box::new(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Consent, cx))),
                )),
            )));
        }
        let send = |intent: Intent| {
            move |env: &Env, cx: &mut App| {
                let intent = intent.clone();
                env.stores.capture.update(cx, |c, cx| c.send(intent, cx));
            }
        };
        let open = |s: Sheet| {
            move |env: &Env, cx: &mut App| {
                let s = s.clone();
                env.nav.update(cx, |n, cx| n.open_sheet(s, cx));
            }
        };
        // Stacked from text scale 1,2, and on phones narrower than 390 pt: half of a 375 sheet is too narrow for
        // «Сфотографировать» on one line.
        let wide = l.large_text() || f32::from(window.viewport_size().width) < 385.;
        let ways = [
            way(
                &l,
                wide,
                "S19-camera",
                Ic::Camera,
                t!("Сфотографировать", "Take a photo"),
                t!("до первой ложки", "before the first bite"),
                self.then(send(Intent::CapturePhoto)),
            ),
            way(
                &l,
                wide,
                "S19-gallery",
                Ic::Images,
                t!("Из галереи", "From your gallery"),
                t!("если что-то не нашлось", "if something was missed"),
                self.then(send(Intent::PickPhotos)),
            ),
            way(
                &l,
                wide,
                "S19-text",
                Ic::Keyboard,
                t!("Написать", "Type it"),
                t!(
                    "«два яйца и 50\u{00A0}г хлеба»",
                    "“two eggs and 50\u{00A0}g of bread”"
                ),
                self.then(open(Sheet::Text)),
            ),
            way(
                &l,
                wide,
                "S19-voice",
                Ic::Mic,
                t!("Наговорить", "Say it"),
                t!("голосом, как в Telegram", "by voice, like in Telegram"),
                self.then(|env: &Env, cx: &mut App| {
                    env.stores
                        .capture
                        .update(cx, |c, cx| c.open_new_draft_voice(cx));
                    env.nav.update(cx, |n, cx| n.open_sheet(Sheet::Voice, cx));
                }),
            ),
        ];
        if wide {
            sheet = sheet.child(col().children(ways));
        } else {
            // Two rows of two; both of a row are as tall as the taller one.
            let [camera, gallery, typed, voice] = ways;
            sheet = sheet
                .child(
                    row()
                        .items_stretch()
                        .gap(px(10.))
                        .child(camera)
                        .child(gallery),
                )
                .child(
                    row()
                        .items_stretch()
                        .mt(px(10.))
                        .gap(px(10.))
                        .child(typed)
                        .child(voice),
                );
        }
        let mut group = crate::components::surface::group(&l).mt(px(12.));
        let mut first = true;
        if let Some(r) = repeat {
            let meal_id = r.meal_id;
            group = group.child(group_row(
                &l,
                "S19-repeat",
                (Ic::RotateCcw, p.accent_ink),
                tf!("Повторить: {}", "Repeat: {}", r.when),
                format!("{} · {}", r.title, fmt::kcal(r.kcal as f64)),
                self.then(move |env: &Env, cx: &mut App| {
                    env.stores.capture.update(cx, |c, cx| {
                        c.send(Intent::RepeatMeal { meal_id }, cx);
                        c.sent(cx);
                    });
                }),
            ));
            first = false;
        }
        let receipt = group_row(
            &l,
            "S19-receipt",
            (Ic::Receipt, p.ink2),
            t!("Чек из магазина", "Store receipt").into(),
            t!("в покупки, не в калории", "to purchases, not calories").into(),
            self.then(send(Intent::CaptureReceipt)),
        );
        group = group.child(if first {
            receipt
        } else {
            receipt.border_t_1().border_color(p.line)
        });
        sheet = sheet.child(group);

        let water = |ml: i32, label: &str| {
            let env = self.env.clone();
            Btn::new(
                ElementId::Name(format!("S19-water-{ml}").into()),
                BtnKind::Water,
                BtnSize::S,
            )
            .label(label.to_string())
            .nowrap()
            .a11y(tf!(
                "Добавить воду: {}",
                "Add water: {}",
                fmt::ml(ml as i64)
            ))
            .mark(format!("S19-water-{ml}"))
            .on_click(move |_, _, cx| {
                env.nav.update(cx, |n, cx| n.close_sheet(cx));
                env.stores.today.update(cx, |t, cx| t.add_water(ml, cx));
            })
        };
        // The person's containers first (ADR-0005 §6.5): up to three, the default one first; a long press opens
        // «Сколько выпил».
        let quick = self.env.stores.containers.read(cx).quick(3);
        let label = row()
            .flex_1()
            .flex_shrink_0()
            .gap(px(6.))
            .child(icon(Ic::GlassWater, 18., p.water_ink))
            .child(text(&l, LABEL, p.water_ink, t!("Вода", "Water")));
        let amounts = row()
            .flex_none()
            .gap(px(8.))
            .child(water(250, "+250"))
            .child(water(330, "+330"))
            .child(water(500, &format!("+500{NBSP}{}", fmt::units::ml())));
        sheet = if quick.is_empty() {
            // The three amounts wrap under «Вода» together when they do not fit next to it.
            sheet.child(
                row()
                    .flex_wrap()
                    .mt(px(12.))
                    .gap(px(8.))
                    .child(label)
                    .child(amounts),
            )
        } else {
            // «Вода», the containers under it, any other amount after them.
            let other = Btn::new("S19-water-other", BtnKind::Water, BtnSize::S)
                .label(t!("Другое", "Other"))
                .nowrap()
                .a11y(t!("Другой объём воды", "Another amount of water"))
                .mark("S19-water-other")
                .on_click(self.then(open(Sheet::WaterAmount)));
            sheet.child(label.flex_none().mt(px(12.))).child(
                row()
                    .flex_wrap()
                    .mt(px(8.))
                    .gap(px(8.))
                    .children(quick.iter().map(|c| self.container_button(&l, c)))
                    .child(other),
            )
        };
        let footer = if play {
            t!(
                "Поделиться фото из любого приложения тоже можно.",
                "You can also share photos from any app."
            )
        } else {
            t!(
                "Фото еды из галереи и так найдутся сами.",
                "I'll find food photos in your gallery myself."
            )
        };
        sheet.child(
            row()
                .mt(px(12.))
                .gap(px(6.))
                .child(icon_w(Ic::Sparkles, 15., 2., p.ink3))
                .child(text(&l, CAPTION, p.ink3, footer)),
        )
    }
}
