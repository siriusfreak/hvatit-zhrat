//! «Сообщить о проблеме», the reports and the tour for real (ADR-0006):
//!
//! - the sheet's details (`hz_core::feedback::Diagnostics::collect`: `app.info`, the server, the account, the
//!   queues, the recent log) and its screenshot (`screens::feedback::capture`, kept as a file next to the queue);
//! - «Отправить»: the report into `feedback.json`, then `SubmitFeedback` (`hz_core::feedback::flush`); offline it
//!   waits and goes with the next foreground; a server without the service gets the support contact;
//! - the shake: `app.shake` follows the setting and the server, a shake event asks S46b (unless the person is busy);
//! - the admin's `ListFeedback`, `SetFeedbackStatus`, `GetFeedbackScreenshot`;
//! - the tour: `Settings.tour_seen`, shown once the person is in and no onboarding runs.

use gpui::{Context, SharedString};
use hz_core::{
    feedback::{self as core, Diagnostics, Queued, Report, Status},
    pb,
    server::ServerInfo,
    time::now_ms,
};

use super::{LiveApp, map, rpc};
use crate::{
    icons::Ic,
    screens::feedback::{
        capture,
        store::{FeedbackIntent, Filter, SendResult, ShotView},
    },
    shell::{
        Env,
        routes::{Route, Sheet},
    },
    stores::Gate,
};

/// How many screenshots a page of S47 fetches for its thumbnails.
const THUMBS: usize = 8;
/// The long edge of those thumbnails (a 44 pt tile at 3x and some room).
const THUMB_EDGE: u32 = 256;

/// The contact of a server as a link: its support page, else `mailto:` its e-mail, else its page; "" = none.
pub(crate) fn contact_url(info: &ServerInfo) -> String {
    let support = super::server::safe_page(&info.support_url);
    if !support.is_empty() {
        return support;
    }
    let c = info.contact.trim();
    if c.contains('@') && !c.contains(' ') && !c.contains('/') {
        return format!("mailto:{c}");
    }
    super::server::safe_page(c)
}

impl LiveApp {
    fn env(&self) -> Env {
        Env {
            stores: self.stores.clone(),
            nav: self.nav.clone(),
        }
    }

    /// What the device remembers of the feedback (the core is there).
    pub(super) fn feedback_ready(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        // Other people's screenshots an admin opened in an earlier run.
        let store = core.store.clone();
        self.disk.blocking(move || core::clear_admin_shots(&store));
        let s = core.settings();
        self.stores.feedback.update(cx, |f, cx| {
            let supported = f.shake_supported;
            f.set_shake(s.shake_to_report, supported, cx);
            f.set_tour_seen(s.tour_seen, cx);
        });
    }

    /// Every view of the session: whether the server takes reports and how to reach its people; the shake follows.
    pub(super) fn feedback_server(
        &mut self,
        info: Option<&pb::GetServerInfoResponse>,
        cx: &mut Context<Self>,
    ) {
        let info = info.map(ServerInfo::from).unwrap_or_default();
        self.contact = contact_url(&info);
        let has_contact = !self.contact.is_empty();
        let was = self.stores.feedback.read(cx).supported;
        self.stores
            .feedback
            .update(cx, |f, cx| f.set_supported(info.feedback, has_contact, cx));
        if was != info.feedback || !self.shake_asked {
            self.apply_shake(cx);
        }
    }

    /// `app.shake`: on while the setting, the server and a signed-in person say so.
    fn apply_shake(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let (on, supported) = {
            let f = self.stores.feedback.read(cx);
            (f.shake_on, f.supported)
        };
        let enabled = on && supported;
        self.shake_asked = true;
        let system = core.platform.system.clone();
        cx.spawn(async move |this, cx| {
            let res = hz_core::rt::on_rt(async move { system.set_shake(enabled).await }).await;
            let can = match res {
                Ok(s) => s,
                Err(e) => {
                    log::info!("feedback: app.shake failed ({:?})", e.code);
                    false
                }
            };
            let _ = this.update(cx, |a, cx| {
                a.stores.feedback.update(cx, |f, cx| {
                    let on = f.shake_on;
                    // The phone's answer is only known while it was asked to listen; a «no» to turning it off
                    // says nothing.
                    let can = if enabled {
                        can
                    } else {
                        f.shake_supported || can
                    };
                    f.set_shake(on, can, cx)
                });
            });
        })
        .detach();
    }

    pub(super) fn feedback_intent(&mut self, f: FeedbackIntent, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        match f {
            FeedbackIntent::Prepare {
                client_id,
                screen,
                shot,
            } => {
                self.collect_diagnostics(client_id.clone(), screen, cx);
                if let Some(route) = shot {
                    self.take_shot(
                        route,
                        move |a, shot, cx| {
                            a.stores
                                .feedback
                                .update(cx, |s, cx| s.shot_taken(&client_id, shot, cx));
                        },
                        cx,
                    );
                }
            }
            FeedbackIntent::Submit { report } => self.submit_report(*report, cx),
            FeedbackIntent::Contact => {
                let url = self.contact.clone();
                if url.is_empty() {
                    self.error(
                        t!(
                            "У этого сервера нет контакта поддержки.",
                            "This server has no support contact."
                        ),
                        cx,
                    );
                    return;
                }
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let _ = hz_core::rt::on_rt(async move { p.system.open_url(url).await }).await;
                })
                .detach();
            }
            FeedbackIntent::SetShake { on } => {
                self.update_device_settings(move |s| s.shake_to_report = on);
                self.apply_shake(cx);
            }
            FeedbackIntent::TourSeen => {
                self.update_device_settings(|s| s.tour_seen = hz_core::TOUR_VERSION);
            }
            FeedbackIntent::LoadReports { filter, before_id } => {
                self.load_reports(filter, before_id, cx)
            }
            FeedbackIntent::SetStatus { id, status } => {
                let fut = rpc!(
                    core,
                    admin.set_feedback_status(pb::SetFeedbackStatusRequest {
                        feedback_id: id,
                        status: status.to_pb(),
                    })
                );
                self.call(cx, fut, move |a, res, cx| match res {
                    Ok(r) => {
                        if let Some(rep) = r.report {
                            let rep = Report::from_pb(&rep);
                            a.stores
                                .feedback
                                .update(cx, |s, cx| s.status_saved(rep, r.new_count, cx));
                        }
                    }
                    Err(e) => {
                        a.error(e.message.clone(), cx);
                        a.stores.feedback.update(cx, |s, cx| s.load(cx));
                    }
                });
            }
            FeedbackIntent::LoadScreenshot { id, thumb } => {
                let edge = if thumb {
                    THUMB_EDGE
                } else {
                    crate::photo::FULL
                };
                let fut = rpc!(
                    core,
                    admin.get_feedback_screenshot(pb::GetFeedbackScreenshotRequest {
                        feedback_id: id,
                        max_edge: edge as i32,
                    })
                );
                let store = core.store.clone();
                self.call(cx, fut, move |a, res, cx| match res {
                    Ok(r) if !r.data.is_empty() => {
                        // A new file every time, removed at the next start or sign-out (`clear_admin_shots`).
                        let path = core::admin_shot_path(&store, id, edge, r.mime == "image/png");
                        let (data, p2) = (r.data.to_vec(), path.clone());
                        let feedback = a.stores.feedback.downgrade();
                        cx.spawn(async move |_, cx| {
                            let written = cx
                                .background_executor()
                                .spawn(async move {
                                    std::fs::create_dir_all(p2.parent().unwrap_or(&p2))?;
                                    std::fs::write(&p2, data)
                                })
                                .await;
                            if written.is_ok() {
                                let key: SharedString = super::photos::file_key(&path).into();
                                let _ = feedback
                                    .update(cx, |s, cx| s.set_screenshot(id, key, thumb, cx));
                            }
                        })
                        .detach();
                    }
                    Ok(_) => {}
                    Err(e) => log::info!("feedback: screenshot {id}: {:?}", e.code),
                });
            }
            FeedbackIntent::Share { text } => {
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let _ =
                        hz_core::rt::on_rt(async move { p.system.share_text(text).await }).await;
                })
                .detach();
            }
            FeedbackIntent::OpenUrl { url } => {
                let url = super::server::safe_page(&url);
                if url.is_empty() {
                    return;
                }
                let p = core.platform.clone();
                cx.spawn(async move |_, _| {
                    let _ = hz_core::rt::on_rt(async move { p.system.open_url(url).await }).await;
                })
                .detach();
            }
        }
    }

    /// A device setting (not the person's): off the UI thread.
    fn update_device_settings(
        &self,
        f: impl FnOnce(&mut hz_core::storage::Settings) + Send + 'static,
    ) {
        let Some(core) = self.core() else { return };
        self.disk.blocking(move || {
            if let Err(e) = core.update_settings(f) {
                log::warn!("feedback: settings not saved: {e}");
            }
        });
    }

    /// The app's details for the draft `client_id`.
    fn collect_diagnostics(&mut self, client_id: String, screen: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let ctx = core::Context {
            server_url: core.api.server().to_string(),
            user_id: self.me.as_ref().map(|m| m.user_id).unwrap_or(0),
            screen,
            online: self.inbox.offline_since.is_none(),
            queued_writes: self.queued_writes(cx),
            queued_uploads: (self.local.groups.len() + self.local.manual.len()) as i32,
            last_sync_ms: self
                .last_sync
                .map(|t| now_ms() - t.elapsed().as_millis() as i64),
        };
        let system = core.platform.system.clone();
        cx.spawn(async move |this, cx| {
            let info = hz_core::rt::on_rt(async move { system.info().await })
                .await
                .unwrap_or_default();
            let d = Diagnostics::collect(&info, &ctx);
            let _ = this.update(cx, |a, cx| {
                a.stores
                    .feedback
                    .update(cx, |s, cx| s.prepared(&client_id, d, cx));
            });
        })
        .detach();
    }

    fn queued_writes(&self, cx: &Context<Self>) -> i32 {
        let containers = self.stores.containers.read(cx).state().outbox.len();
        let reports = self
            .store()
            .map(|s| s.load::<core::Outbox>().items.len())
            .unwrap_or(0);
        (containers + reports) as i32
    }

    /// The screenshot of `route`, kept as a file of the queue.
    fn take_shot(
        &mut self,
        route: Route,
        done: impl FnOnce(&mut LiveApp, Option<ShotView>, &mut Context<LiveApp>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.store() else { return };
        let task = capture::capture(route, cx);
        cx.spawn(async move |this, cx| {
            let shot = match task.await {
                Some(c) => {
                    let kept = cx
                        .background_executor()
                        .spawn(async move { core::keep_shot(&store, &c.bytes, c.width, c.height) })
                        .await;
                    match kept {
                        Ok(s) => Some(ShotView::of(s)),
                        Err(e) => {
                            log::warn!("feedback: the screenshot was not kept: {e}");
                            None
                        }
                    }
                }
                None => None,
            };
            let _ = this.update(cx, |a, cx| done(a, shot, cx));
        })
        .detach();
    }

    fn submit_report(&mut self, q: Queued, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let (store, api) = (core.store.clone(), core.api.clone());
        let id = q.client_id.clone();
        let report = q.clone();
        cx.spawn(async move |this, cx| {
            let out = hz_core::rt::on_rt(async move {
                if let Err(e) = core::enqueue(&store, q) {
                    log::warn!("feedback: the report was not queued: {e}");
                }
                core::flush(&api, &store).await
            })
            .await;
            let _ = this.update(cx, |a, cx| a.flushed(out, Some((id, report)), cx));
        })
        .detach();
    }

    /// Reports queued offline go out (foreground, sign-in).
    pub(super) fn flush_feedback(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if !self.signed_in() || !self.stores.feedback.read(cx).supported {
            return;
        }
        let (store, api) = (core.store.clone(), core.api.clone());
        cx.spawn(async move |this, cx| {
            let out = hz_core::rt::on_rt(async move {
                if store.load::<core::Outbox>().items.is_empty() {
                    return None;
                }
                Some(core::flush(&api, &store).await)
            })
            .await;
            if let Some(out) = out {
                let _ = this.update(cx, |a, cx| a.flushed(out, None, cx));
            }
        })
        .detach();
    }

    /// What a flush did: the report just sent gets its toast; earlier ones are told about quietly.
    fn flushed(
        &mut self,
        out: core::Flushed,
        just: Option<(String, Queued)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(e) = &out.stopped {
            self.report(e, cx);
        }
        let mine = just.as_ref().map(|(id, _)| id.clone());
        for s in &out.sent {
            let r = if Some(&s.client_id) == mine.as_ref() {
                SendResult::Sent {
                    feedback_id: s.feedback_id,
                }
            } else {
                let n = crate::fmt::int(s.feedback_id);
                self.info(
                    Ic::Check,
                    tf!(
                        "Отправил сообщение о проблеме — №{n}",
                        "Sent your report — #{n}"
                    ),
                    cx,
                );
                continue;
            };
            self.stores.feedback.update(cx, |f, cx| f.sent(r, cx));
        }
        for r in out.refused.iter() {
            let report = match &just {
                Some((id, q)) if *id == r.client_id => Box::new(q.clone()),
                _ => Box::new(Queued::new(
                    Default::default(),
                    Default::default(),
                    r.text.clone(),
                    None,
                    None,
                )),
            };
            let res = SendResult::Refused {
                message: r.message.clone(),
                report,
            };
            self.stores.feedback.update(cx, |f, cx| f.sent(res, cx));
        }
        if !out.unsupported.is_empty() {
            // Every report the server would not take, not only the first: none of them is in the queue any more.
            let text = out
                .unsupported
                .iter()
                .map(|r| r.text.trim())
                .collect::<Vec<_>>()
                .join("\n\n");
            let pressed = mine
                .as_ref()
                .is_some_and(|id| out.unsupported.iter().any(|s| &s.client_id == id));
            if pressed {
                // «Отправить» just now: the text goes to the clipboard and the contact opens (S46's promise).
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                let res = SendResult::Unsupported { text };
                self.stores.feedback.update(cx, |f, cx| f.sent(res, cx));
            } else {
                // A flush in the background (a foreground, a sign-in): the clipboard is the person's, so a
                // toast offers the copy instead.
                self.unsent_reports(text, out.unsupported.len(), cx);
            }
            // The server says so now: the app stops offering the sheet.
            self.stores.feedback.update(cx, |f, cx| {
                let c = f.has_contact;
                f.set_supported(false, c, cx)
            });
        }
        let waiting = mine.as_ref().is_some_and(|id| {
            !out.sent.iter().any(|s| &s.client_id == id)
                && !out.refused.iter().any(|s| &s.client_id == id)
                && !out.unsupported.iter().any(|s| &s.client_id == id)
        });
        if waiting {
            self.stores
                .feedback
                .update(cx, |f, cx| f.sent(SendResult::Queued, cx));
        }
    }

    /// Reports queued for a server that turned out to take none: a toast that stays, with «Скопировать».
    fn unsent_reports(&self, text: String, n: usize, cx: &mut Context<Self>) {
        if self.gate == Gate::SignedOut {
            return;
        }
        let toasts = self.stores.toasts.downgrade();
        let id = self.stores.toasts.update(cx, |t, _| t.reserve());
        let copy = crate::stores::ToastAction {
            label: t!("Скопировать", "Copy").into(),
            run: std::rc::Rc::new(move |_, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                let _ = toasts.update(cx, |t, cx| {
                    t.dismiss(id, cx);
                    t.info(
                        Ic::Check,
                        t!("Текст в буфере обмена", "The text is in the clipboard"),
                        None,
                        cx,
                    );
                });
            }),
        };
        let msg = if n == 1 {
            t!(
                "Сообщение о проблеме не ушло: этот сервер их не принимает. Скопируй текст и напиши поддержке",
                "Your report was not sent: this server takes no reports. Copy the text and write to its support"
            )
            .to_string()
        } else {
            let n = crate::fmt::int(n as i64);
            tf!(
                "Сообщения о проблемах ({n}) не ушли: этот сервер их не принимает. Скопируй текст и напиши поддержке",
                "{n} reports were not sent: this server takes no reports. Copy the text and write to its support"
            )
        };
        self.stores.toasts.update(cx, |t, cx| {
            t.show_as(id, Ic::Info, msg, Some(copy), None, false, cx)
        });
    }

    fn load_reports(&mut self, filter: Filter, before_id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let statuses = filter.statuses().into_iter().map(Status::to_pb).collect();
        let fut = rpc!(
            core,
            admin.list_feedback(pb::ListFeedbackRequest {
                statuses,
                limit: 50,
                before_id,
            })
        );
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let list: Vec<Report> = r.reports.iter().map(Report::from_pb).collect();
                // The thumbnails of the first rows (the rest when their report is opened).
                let missing: Vec<i64> = {
                    let f = a.stores.feedback.read(cx);
                    list.iter()
                        .filter(|x| x.has_screenshot && f.thumb(x.id).is_none())
                        .take(THUMBS)
                        .map(|x| x.id)
                        .collect()
                };
                a.stores.feedback.update(cx, |s, cx| {
                    s.set_reports(filter, before_id, list, r.new_count, r.next_before_id, cx)
                });
                for id in missing {
                    a.feedback_intent(FeedbackIntent::LoadScreenshot { id, thumb: true }, cx);
                }
            }
            Err(e) => {
                let le = map::load_error(&e);
                a.stores
                    .feedback
                    .update(cx, |s, cx| s.reports_failed(le, cx));
            }
        });
    }

    /// The badge of «Отзывы» on S32 / S35: the count of new ones.
    pub(super) fn load_feedback_count(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let admin = self.me.as_ref().is_some_and(|m| m.is_admin);
        if !admin || !self.stores.feedback.read(cx).supported {
            return;
        }
        let fut = rpc!(
            core,
            admin.list_feedback(pb::ListFeedbackRequest {
                statuses: vec![Status::New.to_pb()],
                limit: 1,
                before_id: 0,
            })
        );
        self.call(cx, fut, move |a, res, cx| {
            if let Ok(r) = res {
                a.stores
                    .feedback
                    .update(cx, |s, cx| s.set_new_count(r.new_count, cx));
            }
        });
    }

    /// The phone was shaken: S46b, unless the person is busy (§5.4).
    pub(super) fn shaken(&mut self, cx: &mut Context<Self>) {
        let busy = {
            let nav = self.nav.read(cx);
            let route = nav.current(self.gate);
            matches!(
                nav.sheet(),
                Some(Sheet::Feedback | Sheet::Text | Sheet::Voice)
            ) || matches!(route, Route::Tour)
                || self.stores.account.read(cx).onboarding.active
                || self.voice_started.is_some()
        };
        let may = self.stores.feedback.read(cx).may_ask();
        if self.gate != Gate::Ready || busy || !may {
            log::info!("feedback: a shake not asked about");
            return;
        }
        let route = self.nav.read(cx).current(self.gate);
        if let Some(core) = self.core() {
            core.platform
                .system
                .haptic(hz_core::platform::Haptic::Light);
        }
        self.take_shot(
            route,
            |a, shot, cx| {
                a.stores.feedback.update(cx, |s, cx| s.ask(shot, cx));
            },
            cx,
        );
    }

    /// After the onboarding or at a cold start of a person who did it before the tour existed.
    pub(super) fn maybe_tour(&mut self, cx: &mut Context<Self>) {
        let env = self.env();
        crate::screens::feedback::tour::maybe_show(&env, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contact_is_a_link_the_app_may_open() {
        let mut i = ServerInfo {
            contact: "help@example.org".into(),
            ..Default::default()
        };
        assert_eq!(contact_url(&i), "mailto:help@example.org");
        i.support_url = "https://example.org/help".into();
        assert_eq!(contact_url(&i), "https://example.org/help");
        let j = ServerInfo {
            contact: "tel:+123".into(),
            ..Default::default()
        };
        assert_eq!(contact_url(&j), "");
        assert_eq!(contact_url(&ServerInfo::default()), "");
    }
}
