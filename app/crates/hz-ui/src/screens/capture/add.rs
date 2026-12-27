//! S19 · Что добавим? — the sheet over the current tab (DESIGN.md §10 S19).
//!
//! `H2` «Что добавим?» and the close button; four tiles (camera, gallery, text, voice); a group with «Повторить:
//! как вчера утром» (the latest meal of this kind) and «Чек из магазина»; the water row with +250 / +330 / +500 мл;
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
    components::{
        Action, Btn, BtnKind, BtnSize, col, row,
        surface::{BannerKind, banner},
        text,
    },
    design::{BODY, BODY_M, CAPTION, LABEL, Look, look},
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

/// A tile of the 2 × 2 grid: `bg`, 1 px `line`, radius 18, padding 14; a 44 `accent_tint` tile with the icon 22,
/// the title in `BODY_M` and the hint in `CAPTION` `ink3`. From text scale 1,2 the tiles stack (§4.4): each one
/// takes the full width with the icon before its words, so «Сфотографировать» keeps its line.
fn tile(
    l: &Look,
    id: &'static str,
    ic: Ic,
    title: &str,
    hint: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let wide = l.large_text();
    let shape = if wide {
        row().gap(px(12.))
    } else {
        col().flex_1().min_w_0().gap(px(10.))
    };
    shape
        .id(id)
        .relative()
        .p(px(14.))
        .bg(p.bg)
        .border_1()
        .border_color(p.line)
        .rounded(px(18.))
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Button)
        .aria_label(format!("{title}: {hint}"))
        .child(
            div()
                .flex_none()
                .size(px(44.))
                .rounded(px(14.))
                .bg(p.accent_tint)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(ic, 22., p.accent_ink)),
        )
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, BODY_M, p.ink, title.to_string()))
                .child(text(l, CAPTION, p.ink3, hint.to_string())),
        )
        .child(marks::mark(id))
        .on_click(on_click)
}

/// A row of the group: min 52, padding 0 16, gap 12; icon 20 in `icon_colour`, title 15/20, the hint, a chevron.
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
        .min_h(px(52.))
        .px(px(16.))
        .gap(px(12.))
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

impl Render for AddSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                Some("ИИ не видит фото"),
                "Нет согласия: снимки ждут на телефоне и не уходят.",
                Some((
                    "Согласиться",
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
        let tiles = [
            tile(
                &l,
                "S19-camera",
                Ic::Camera,
                "Сфотографировать",
                "до первой ложки",
                self.then(send(Intent::CapturePhoto)),
            ),
            tile(
                &l,
                "S19-gallery",
                Ic::Images,
                "Из галереи",
                "если что-то не нашлось",
                self.then(send(Intent::PickPhotos)),
            ),
            tile(
                &l,
                "S19-text",
                Ic::Keyboard,
                "Написать",
                "«два яйца и 50\u{00A0}г хлеба»",
                self.then(open(Sheet::Text)),
            ),
            tile(
                &l,
                "S19-voice",
                Ic::Mic,
                "Наговорить",
                "голосом, как в Telegram",
                self.then(|env: &Env, cx: &mut App| {
                    env.stores
                        .capture
                        .update(cx, |c, cx| c.open_new_draft_voice(cx));
                    env.nav.update(cx, |n, cx| n.open_sheet(Sheet::Voice, cx));
                }),
            ),
        ];
        if l.large_text() {
            sheet = sheet.child(col().gap(px(8.)).children(tiles));
        } else {
            // Two rows of two; `align-items: center` as on the board: a tile with a one-line hint stays centred
            // against a taller one.
            let [camera, gallery, typed, voice] = tiles;
            sheet = sheet
                .child(row().gap(px(10.)).child(camera).child(gallery))
                .child(row().mt(px(10.)).gap(px(10.)).child(typed).child(voice));
        }
        let mut group = crate::components::surface::group(&l).mt(px(12.));
        let mut first = true;
        if let Some(r) = repeat {
            let meal_id = r.meal_id;
            group = group.child(group_row(
                &l,
                "S19-repeat",
                (Ic::RotateCcw, p.accent_ink),
                format!("Повторить: {}", r.when),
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
            "Чек из магазина".into(),
            "в покупки, не в калории".into(),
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
            .a11y(format!("Добавить воду: {}", fmt::ml(ml as i64)))
            .mark(format!("S19-water-{ml}"))
            .on_click(move |_, _, cx| {
                env.nav.update(cx, |n, cx| n.close_sheet(cx));
                env.stores.today.update(cx, |t, cx| t.add_water(ml, cx));
            })
        };
        sheet = sheet.child(
            row()
                .mt(px(12.))
                .gap(px(8.))
                .child(
                    row()
                        .flex_1()
                        .gap(px(6.))
                        .child(icon(Ic::GlassWater, 18., p.water_ink))
                        .child(text(&l, LABEL, p.water_ink, "Вода")),
                )
                .child(water(250, "+250"))
                .child(water(330, "+330"))
                .child(water(500, &format!("+500{NBSP}мл"))),
        );
        let footer = if play {
            "Поделиться фото из любого приложения тоже можно."
        } else {
            "Фото еды из галереи и так найдутся сами."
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
