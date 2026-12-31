//! S47 · Админ: отзывы — `/admin/feedback`, and S47b · one report — `/admin/feedback/:id` (ADR-0006 §7, §9).
//!
//! S47: «Новые · Все · Готово» (the new ones with their count), a row per report: the kind's icon, the author,
//! «№123 · сегодня, 14:05 · iOS 1.0 (42)», two lines of the text, the screenshot's thumbnail and the dot of a new
//! one; «Ещё» at the end of a page; «Пока тихо» without any. S47b: the author, the kind and the status, the whole
//! text, the screenshot (a tap: the whole of it), «Сведения» with the log, «Скопировать сведения», «Готово» /
//! «Снова новый», «Написать в Telegram» when the author has a Telegram name. Opening a new report makes it «seen».

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use hz_core::feedback::{Kind, Report, Source, Status};

use super::store::{FeedbackStore, Filter};
use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        chips::{TagKind, row_badge, tag},
        chrome::avatar,
        col,
        controls::segmented,
        row,
        surface::{BannerKind, banner, card, group},
        text,
    },
    design::{BODY, BODY_M, CAPTION, H3, Look, R_CARD, R_MD, R_SM, look},
    icons::{Ic, icon},
    marks,
    photo::PhotoTile,
    screens::onboarding::kit::{
        back_action, back_label, bottom, list_end, screen, screen_with, sectioned, top,
    },
    shell::{Env, routes::Route},
};

/// The kind's icon and its colour.
fn kind_icon(l: &Look, k: Kind) -> AnyElement {
    let p = l.p;
    match k {
        Kind::Bug => icon(Ic::TriangleAlert, 20., p.bad_ink),
        Kind::Idea => icon(Ic::Sparkles, 20., p.accent_ink),
        Kind::Other => icon(Ic::MessageCircle, 20., p.ink2),
    }
    .into_any_element()
}

/// «сегодня, 14:05», «вчера, 09:12», «чт, 24 дек, 18:40».
pub fn when_line(ms: i64, cx: &App) -> String {
    let now = crate::platform::now(cx);
    let tz = now.time_zone().clone();
    let z = jiff::Timestamp::from_millisecond(ms)
        .unwrap_or_default()
        .to_zoned_datetime(tz);
    let day = hz_core::format::day_label(z.date(), now.date());
    format!("{day}, {}", hz_core::format::clock(z.hour(), z.minute()))
}

/// «№123 · сегодня, 14:05 · iOS 1.0 (42)».
pub fn meta_line(r: &Report, cx: &App) -> String {
    let n = crate::fmt::int(r.id);
    let mut parts = vec![tf!("№{n}", "#{n}"), when_line(r.received_ms, cx)];
    if let Some(d) = &r.diagnostics {
        let os = match d.platform.as_str() {
            "ios" => "iOS",
            "android" => "Android",
            _ => "",
        };
        let v = d.version_line();
        let s = [os, v.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        if !s.is_empty() {
            parts.push(s);
        }
    }
    if r.source == Some(Source::Shake) {
        parts.push(t!("встряхнул", "shaken").into());
    }
    parts.join(" · ")
}

/// «Пока тихо» / «Новых сообщений нет».
fn empty(l: &Look, filter: Filter) -> gpui::Div {
    let p = l.p;
    col()
        .items_center()
        .gap(px(8.))
        .py(px(48.))
        .child(icon(Ic::MessageCircle, 32., p.ink3))
        .child(text(l, H3, p.ink, t!("Пока тихо", "All quiet")).text_center())
        .child(
            text(
                l,
                CAPTION,
                p.ink3,
                match filter {
                    Filter::New => t!("Новых сообщений нет", "No new reports"),
                    Filter::Done => t!("Готовых пока нет", "Nothing done yet"),
                    Filter::All => t!("Сообщений пока нет", "No reports yet"),
                },
            )
            .text_center(),
        )
}

pub struct FeedbackListScreen {
    env: Env,
    store: Entity<FeedbackStore>,
    _subs: Vec<Subscription>,
}

impl FeedbackListScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.feedback.clone();
        let subs = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        store.update(cx, |s, cx| s.load(cx));
        Self {
            env,
            store,
            _subs: subs,
        }
    }
}

impl Render for FeedbackListScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::AdminFeedback, cx),
                back_action(&self.env),
            )),
            Route::AdminFeedback.title(),
            None,
        );
        let s = self.store.read(cx);
        let (filter, reports, new_count, loading, loaded, error, more) = (
            s.filter,
            s.reports.clone(),
            s.new_count,
            s.loading,
            s.loaded,
            s.error.clone(),
            s.next_before != 0,
        );
        let shots: std::collections::HashMap<i64, gpui::SharedString> = reports
            .iter()
            .filter_map(|r| Some((r.id, s.thumb(r.id)?)))
            .collect();
        let labels: Vec<String> = Filter::ALL
            .iter()
            .map(|f| match f {
                Filter::New if new_count > 0 => format!("{} {}", f.label(), new_count),
                f => f.label().to_string(),
            })
            .collect();
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let selected = Filter::ALL.iter().position(|f| *f == filter).unwrap_or(0);
        let store = self.store.clone();
        let seg = div()
            .relative()
            .child(segmented(
                &l,
                "admin-feedback-filter",
                &label_refs,
                selected,
                move |i, _, cx| store.update(cx, |s, cx| s.select(Filter::ALL[i], cx)),
            ))
            .child(marks::mark("S47-filter"));

        let shown: Vec<Report> = reports
            .into_iter()
            .filter(|r| filter.takes(r.status) || filter == Filter::New)
            .collect();
        let list: AnyElement = if shown.is_empty() && loaded {
            empty(&l, filter).into_any_element()
        } else if shown.is_empty() && error.is_some() {
            let e = error.clone().unwrap_or(crate::stores::LoadError {
                message: String::new(),
                offline: false,
            });
            let store = self.store.clone();
            banner(
                &l,
                "admin-feedback-error",
                if e.offline {
                    BannerKind::Quiet
                } else {
                    BannerKind::Error
                },
                if e.offline { Ic::WifiOff } else { Ic::CircleX },
                None,
                &e.message,
                Some((
                    t!("Повторить", "Retry"),
                    Box::new(move |_, _, cx| store.update(cx, |s, cx| s.load(cx))),
                )),
            )
            .into_any_element()
        } else if shown.is_empty() {
            col()
                .gap(px(8.))
                .children((0..3).map(|_| div().h(px(72.)).rounded(px(R_CARD)).bg(p.subtle)))
                .into_any_element()
        } else {
            let n = shown.len();
            let mut g = group(&l);
            for (i, r) in shown.into_iter().enumerate() {
                let nav = self.env.nav.clone();
                let id = r.id;
                let thumb = r.has_screenshot.then(|| {
                    let key = shots.get(&id).cloned();
                    match key {
                        Some(k) => PhotoTile::new(k, 44.)
                            .size(36., 56.)
                            .radius(R_SM)
                            .into_any_element(),
                        None => div()
                            .w(px(36.))
                            .h(px(56.))
                            .rounded(px(R_SM))
                            .bg(p.subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Ic::Image, 18., p.ink3))
                            .into_any_element(),
                    }
                });
                let dot = (r.status == Status::New)
                    .then(|| div().size(px(8.)).rounded(px(4.)).bg(p.accent).flex_none());
                let item = row()
                    .id(gpui::ElementId::Name(format!("admin-report-{id}").into()))
                    .relative()
                    .items_start()
                    .gap(px(12.))
                    .min_h(px(64.))
                    .px(px(14.))
                    .py(px(12.))
                    .when(i + 1 < n, |d| d.border_b_1().border_color(p.line))
                    .cursor_pointer()
                    .role(Role::Button)
                    .child(div().pt(px(1.)).child(kind_icon(&l, r.kind)))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(text(&l, BODY_M, p.ink, r.author()))
                            .child(text(&l, CAPTION, p.ink3, meta_line(&r, cx)))
                            .child(
                                text(&l, BODY, p.ink2, r.text.clone())
                                    .line_clamp(2)
                                    .text_ellipsis(),
                            ),
                    )
                    .children(thumb)
                    .children(dot.map(|d| div().pt(px(6.)).child(d)))
                    .child(marks::mark(format!("S47-report-{id}")))
                    .on_click(move |_, _, cx| {
                        nav.update(cx, |n, cx| n.push(Route::AdminReport { id }, cx))
                    });
                g = g.child(item);
            }
            g.into_any_element()
        };
        let more_btn = more.then(|| {
            let store = self.store.clone();
            Btn::new("admin-feedback-more", BtnKind::Secondary, BtnSize::M)
                .label(t!("Ещё", "More"))
                .block()
                .busy(loading)
                .mark("S47-more")
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.more(cx)))
        });
        let body = col()
            .px(px(16.))
            .pb(px(list_end(cx, 40.)))
            .gap(px(10.))
            .child(seg)
            .child(list)
            .children(more_btn);
        screen("admin-feedback", &l, top_bar, body, cx)
    }
}

pub struct ReportScreen {
    env: Env,
    store: Entity<FeedbackStore>,
    id: i64,
    _subs: Vec<Subscription>,
}

impl ReportScreen {
    pub fn new(env: Env, id: i64, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.feedback.clone();
        let subs = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        store.update(cx, |s, cx| s.opened(id, cx));
        Self {
            env,
            store,
            id,
            _subs: subs,
        }
    }
}

impl Render for ReportScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let report = self.store.read(cx).report(self.id).cloned();
        let n = crate::fmt::int(self.id);
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::AdminReport { id: self.id }, cx),
                back_action(&self.env),
            )),
            &tf!("№{n}", "#{n}"),
            None,
        );
        let Some(r) = report else {
            let body = col().px(px(16.)).child(text(
                &l,
                BODY,
                p.ink2,
                t!("Сообщение не найдено.", "Report not found."),
            ));
            return screen("admin-report", &l, top_bar, body, cx);
        };
        let shot_key = self.store.read(cx).screenshots.get(&r.id).cloned();
        let letter: String = r
            .author()
            .trim_start_matches('@')
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default();
        let mut who = vec![];
        if !r.username.is_empty() {
            who.push(format!("@{}", r.username));
        }
        who.push(format!("id {}", r.user_id));
        let head = row()
            .gap(px(12.))
            .px(px(4.))
            .py(px(4.))
            .child(avatar(&l, &letter, 44.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text(&l, BODY_M, p.ink, r.author()))
                    .child(text(&l, CAPTION, p.ink3, who.join(" · "))),
            );
        let (status_kind, status_word) = match r.status {
            Status::New => (TagKind::Warn, r.status.label()),
            Status::Seen => (TagKind::Plain, r.status.label()),
            Status::Done => (TagKind::Good, r.status.label()),
        };
        let tags = row()
            .flex_wrap()
            .gap(px(8.))
            .child(tag(&l, TagKind::Plain, None, r.kind.label()))
            .child(tag(&l, status_kind, None, status_word))
            .child(text(&l, CAPTION, p.ink3, when_line(r.received_ms, cx)));
        let body_text = card(&l)
            .p(px(14.))
            .child(text(&l, BODY, p.ink, r.text.clone()));
        let shot = r.has_screenshot.then(|| {
            let ratio = if r.screenshot_width > 0 && r.screenshot_height > 0 {
                r.screenshot_height as f32 / r.screenshot_width as f32
            } else {
                2.16
            };
            let w = 160.;
            let h = (w * ratio).min(360.);
            let tile: AnyElement = match shot_key {
                Some(k) => PhotoTile::new(k, w)
                    .size(w, h)
                    .edge(crate::photo::FULL)
                    .radius(R_MD)
                    .into_any_element(),
                None => div()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(R_MD))
                    .bg(p.subtle)
                    .into_any_element(),
            };
            row()
                .justify_center()
                .child(
                    div()
                        .rounded(px(R_MD + 1.))
                        .border(px(1.))
                        .border_color(p.line)
                        .child(tile),
                )
                .child(marks::mark("S47b-shot"))
        });
        let narrow = f32::from(window.viewport_size().width) < 360. || l.large_text();
        let details = r.diagnostics.as_ref().map(|d| {
            let store = self.store.clone();
            let txt = d.preview();
            sectioned(
                &l,
                t!("сведения", "details"),
                None,
                col()
                    .gap(px(10.))
                    .child(
                        card(&l)
                            .p(px(14.))
                            .child(super::sheet::details_list(&l, d, narrow)),
                    )
                    .child(
                        Btn::new("admin-report-copy", BtnKind::Secondary, BtnSize::M)
                            .label(t!("Скопировать сведения", "Copy the details"))
                            .icon(Ic::Share2)
                            .block()
                            .mark("S47b-copy")
                            .on_click(move |_, _, cx| {
                                let t = txt.clone();
                                store.update(cx, |s, cx| s.share(t, cx))
                            }),
                    ),
            )
        });
        let no_details = r.diagnostics.is_none().then(|| {
            text(
                &l,
                CAPTION,
                p.ink3,
                t!(
                    "Сведения о приложении человек не приложил.",
                    "The person left the app details out."
                ),
            )
        });
        let (store1, id) = (self.store.clone(), r.id);
        let status_btn = if r.status == Status::Done {
            Btn::new("admin-report-reopen", BtnKind::Secondary, BtnSize::M)
                .label(t!("Снова новый", "Mark as new"))
                .icon(Ic::RotateCcw)
                .block()
                .mark("S47b-reopen")
                .on_click(move |_, _, cx| {
                    store1.update(cx, |s, cx| s.set_status(id, Status::New, cx))
                })
        } else {
            Btn::new("admin-report-done", BtnKind::Primary, BtnSize::M)
                .label(t!("Готово", "Done"))
                .icon(Ic::Check)
                .block()
                .mark("S47b-done")
                .on_click(move |_, _, cx| {
                    store1.update(cx, |s, cx| s.set_status(id, Status::Done, cx))
                })
        };
        let telegram = r.telegram_url().map(|url| {
            let store = self.store.clone();
            Btn::new("admin-report-telegram", BtnKind::Tertiary, BtnSize::M)
                .label(t!("Написать в Telegram", "Message on Telegram"))
                .icon(Ic::Send)
                .block()
                .mark("S47b-telegram")
                .on_click(move |_, _, cx| {
                    let u = url.clone();
                    store.update(cx, |s, cx| s.open_url(u, cx))
                })
        });
        let foot = bottom(cx, 16., 24.).child(status_btn).children(telegram);
        let body = col()
            .px(px(16.))
            .pb(px(24.))
            .gap(px(10.))
            .child(head)
            .child(tags)
            .child(body_text)
            .children(shot)
            .children(details)
            .children(no_details);
        screen_with("admin-report", &l, top_bar, body, foot, cx)
    }
}

/// S35's row «Отзывы» with the count of new ones (on a server with reports).
pub fn users_row(l: &Look, env: &Env, cx: &App) -> Option<crate::screens::onboarding::kit::SRow> {
    let s = env.stores.feedback.read(cx);
    if !s.supported {
        return None;
    }
    let n = s.new_count.max(0) as u32;
    let line = match n {
        0 => t!("новых нет", "nothing new").to_string(),
        n => crate::fmt::count(n as i64, NEW_REPORTS),
    };
    let nav = env.nav.clone();
    let mut r =
        crate::screens::onboarding::kit::SRow::new("admin-users-feedback", t!("Отзывы", "Reports"))
            .icon(Ic::MessageCircle)
            .min_h(56.)
            .subtitle(line)
            .chevron()
            .mark("admin-users-feedback")
            .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::AdminFeedback, cx)));
    if let Some(b) = row_badge(l, n) {
        r = r.trailing(b.mr(px(2.)));
    }
    Some(r)
}

/// «1 новый», «3 новых» / «1 new», «3 new».
pub const NEW_REPORTS: hz_core::format::Forms =
    hz_core::format::forms(["новый", "новых", "новых"], ["new", "new"]);
