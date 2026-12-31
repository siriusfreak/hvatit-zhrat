//! Getting food in and changing it (DESIGN.md S16, S19–S22, S29, S30): the camera, the picker and «Поделиться»
//! through the photo pipeline (`Core.photos`: uploaded and submitted, queued when the network is away), text and
//! voice drafts, voice corrections (`Transcribe`), saved meals (`GetMeal`, `UpdateMeal`, `EditMealWithText`,
//! `DeleteMeal`) and receipts.
//!
//! Nothing the person typed or said is lost to a failed call: the text comes back into its sheet, a recording is
//! kept for another «Отправить», and both keep their client_group_id, so a retry after a lost answer makes no
//! second draft.

use std::rc::Rc;

use gpui::Context;
use hz_core::{
    pb,
    photos::{CaptureError, Sent},
    platform::Recording,
    time::to_proto,
};
use jiff::civil::Date;

use super::{LiveApp, map, persist::blocking, rpc};
use crate::{
    fmt::{self, Clock},
    icons::Ic,
    shell::routes::Sheet,
    stores::{Gate, Per100, ToastAction, VoiceFor},
};

/// A new idempotency key of a draft (`client_group_id`).
fn new_group_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The toast of a text that did not go out (it is back in its sheet).
fn text_back_message(e: &hz_core::api::ApiError) -> String {
    if e.is_offline() {
        t!(
            "Нет связи — текст не ушёл. Он сохранён: открой и отправь ещё раз.",
            "No connection — the text didn't go out. It's saved: open it and send again."
        )
        .into()
    } else {
        tf!(
            "{} Текст сохранён.",
            "{} The text is saved.",
            e.message.trim_end()
        )
    }
}

fn capture_message(e: &CaptureError) -> String {
    match e {
        CaptureError::Platform(p) => fmt::capitalize(&p.message),
        CaptureError::Api(a) => a.message.clone(),
        CaptureError::Empty => e.to_string(),
    }
}

impl LiveApp {
    // ------------------------------------------------ S19

    /// «Сфотографировать» (`receipt`: «Чек из магазина»): the camera, then one draft.
    pub(super) fn capture_photo(&mut self, receipt: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let caption = if receipt {
            t!("Это чек из магазина", "This is a store receipt").to_string()
        } else {
            String::new()
        };
        cx.spawn(async move |this, cx| {
            let res = core.photos.capture(caption).await;
            let _ = this.update(cx, |a, cx| a.captured(res, cx));
        })
        .detach();
    }

    /// «Из галереи» (`receipt`: «Добавить PDF или список покупок»: there is no document picker on the phones'
    /// bridge, so a receipt comes as photos too).
    pub(super) fn pick_photos(&mut self, receipt: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let caption = if receipt {
            t!("Это чек из магазина", "This is a store receipt").to_string()
        } else {
            String::new()
        };
        cx.spawn(async move |this, cx| {
            let res = core.photos.pick(10, caption).await;
            let _ = this.update(cx, |a, cx| a.captured(res, cx));
        })
        .detach();
    }

    fn captured(&mut self, res: Result<Option<Sent>, CaptureError>, cx: &mut Context<Self>) {
        // What waits in the queue (or went) changed: the cards follow.
        self.refresh_local(cx);
        if let Err(CaptureError::Api(e)) = &res {
            self.report(e, cx);
        }
        match res {
            Ok(Some(s)) => self.sent(s, cx),
            // The person closed the camera or the picker.
            Ok(None) => {}
            Err(CaptureError::Api(e))
                if e.is_offline() || e.has_reason(pb::Reason::StorageUnavailable) =>
            {
                // Kept in the queue: the card «ждут сети» says what happens.
                self.publish(cx);
                self.info(
                    crate::icons::Ic::WifiOff,
                    t!(
                        "Нет связи — фото уйдут сами, как появится",
                        "No connection — the photos will go out once it's back"
                    ),
                    cx,
                );
            }
            Err(e) => {
                self.publish(cx);
                self.error(capture_message(&e), cx);
            }
        }
    }

    /// Photos sent by hand became a draft («Отправил — черновик появится в «Нашлось»»), or joined the draft of
    /// their meal: «Добавил к обеду · 13:05 — Отдельно» (ADR-0004 §5).
    pub(super) fn sent(&mut self, s: Sent, cx: &mut Context<Self>) {
        let id = s.draft.id;
        self.upsert(s.draft);
        self.publish(cx);
        if !s.joined || id == 0 {
            self.stores.capture.update(cx, |c, cx| c.sent(cx));
            return;
        }
        let shown = self
            .stores
            .inbox
            .read(cx)
            .drafts
            .iter()
            .find(|d| d.id == id)
            .map(|d| (d.meal, d.from));
        let saved = s.joined_meal_id != 0;
        let (meal, at) = shown.unwrap_or_else(|| {
            let (_, at) = map::local(hz_core::time::now_ms(), &self.tz());
            (crate::model::MealType::of_hour(at.hour()), at)
        });
        let group = s.group_id;
        self.stores
            .capture
            .update(cx, |c, cx| c.joined(id, group, meal, at, saved, cx));
    }

    /// The text sheet: `SubmitText` (the time the person picked, else now). A text that did not go out comes
    /// back into the sheet; sent again it keeps its client_group_id (one draft, however many tries).
    pub(super) fn submit_text(
        &mut self,
        text: String,
        eaten_at: Option<(Date, Clock)>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let tz = self.tz();
        let gid = self.text_ids.remove(&text).unwrap_or_else(new_group_id);
        let req = pb::SubmitTextRequest {
            text: text.clone(),
            eaten_at: eaten_at
                .and_then(|(d, t)| map::instant(d, t, &tz))
                .map(to_proto),
            client_group_id: gid.clone(),
        };
        let fut = rpc!(core, capture.submit_text(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(d) = r.draft {
                    a.upsert(d);
                }
                a.publish(cx);
            }
            Err(e) => {
                a.text_ids.insert(text.clone(), gid);
                a.stores
                    .capture
                    .update(cx, |c, cx| c.text_failed(text, eaten_at, cx));
                a.text_back(text_back_message(&e), cx);
            }
        });
    }

    /// The error toast of a text that is back in its sheet: «Открыть» opens it (§9.18: it stays until tapped).
    fn text_back(&self, message: String, cx: &mut Context<Self>) {
        if self.gate == Gate::SignedOut {
            return;
        }
        let toasts = self.stores.toasts.downgrade();
        let nav = self.nav.downgrade();
        let id = self.stores.toasts.update(cx, |t, _| t.reserve());
        let open = ToastAction {
            label: t!("Открыть", "Open").into(),
            run: Rc::new(move |_, cx| {
                let _ = toasts.update(cx, |t, cx| t.dismiss(id, cx));
                let _ = nav.update(cx, |n, cx| n.open_sheet(Sheet::Text, cx));
            }),
        };
        self.stores.toasts.update(cx, |t, cx| {
            t.show_as(id, Ic::CircleX, message, Some(open), None, false, cx)
        });
    }

    /// «Повторить: как вчера утром»: that meal's name and items as a text draft (one draft, however many
    /// tries).
    pub(super) fn repeat_meal(&mut self, meal_id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let gid = self
            .repeat_ids
            .entry(meal_id)
            .or_insert_with(new_group_id)
            .clone();
        let fut = async move {
            let m = api
                .unary(pb::GetMealRequest { meal_id }, |c, r| async move {
                    c.diary().get_meal(r).await
                })
                .await?
                .meal
                .unwrap_or_default();
            let req = pb::SubmitTextRequest {
                text: map::repeat_text(&m),
                eaten_at: None,
                client_group_id: gid,
            };
            api.unary(req, |c, r| async move { c.capture().submit_text(r).await })
                .await
        };
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                a.repeat_ids.remove(&meal_id);
                if let Some(d) = r.draft {
                    a.upsert(d);
                }
                a.publish(cx);
            }
            Err(e) => a.error(e.message, cx),
        });
    }

    // ------------------------------------------------ the recorder (S20, the composers' mic)

    pub(super) fn start_voice(&mut self, purpose: VoiceFor, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        self.discard_recording();
        let audio = core.platform.audio.clone();
        cx.spawn(async move |this, cx| {
            let res = hz_core::rt::on_rt(async move { audio.start().await }).await;
            let _ = this.update(cx, |a, cx| match res {
                Ok(()) => a.voice_started = Some(std::time::Instant::now()),
                Err(e) => {
                    log::info!("live: the recorder did not start for {purpose:?}: {e}");
                    let msg = if e.code == hz_core::platform::ErrorCode::Denied {
                        t!(
                            "Нет доступа к микрофону — разреши его в настройках телефона.",
                            "No access to the microphone — allow it in your phone's settings."
                        )
                        .to_string()
                    } else {
                        fmt::capitalize(&e.message)
                    };
                    a.stores.capture.update(cx, |c, cx| c.voice_failed(msg, cx));
                }
            });
        })
        .detach();
    }

    /// The recorder stopped and keeps the audio: its transcript comes for the person to correct.
    pub(super) fn pause_voice(&mut self, _purpose: VoiceFor, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let audio = core.platform.audio.clone();
        let api = core.api.clone();
        cx.spawn(async move |this, cx| {
            let rec = hz_core::rt::on_rt(async move { audio.stop().await }).await;
            let rec = match rec {
                Ok(r) => r,
                Err(e) => {
                    let _ = this.update(cx, |a, cx| {
                        a.stores
                            .capture
                            .update(cx, |c, cx| c.voice_failed(fmt::capitalize(&e.message), cx))
                    });
                    return;
                }
            };
            let path = rec.path.clone();
            let bytes = blocking(move || std::fs::read(&path).unwrap_or_default()).await;
            let mime = rec.mime.clone();
            let _ = this.update(cx, |a, _| a.recording = Some((rec, new_group_id())));
            let text = api
                .upload(
                    pb::TranscribeRequest {
                        audio: bytes.into(),
                        mime,
                    },
                    |c, r| async move { c.capture().transcribe(r).await },
                )
                .await;
            let _ = this.update(cx, |a, cx| match text {
                Ok(t) => a
                    .stores
                    .capture
                    .update(cx, |c, cx| c.set_transcript(t.text, cx)),
                Err(e) => {
                    a.report(&e, cx);
                    a.error(e.message, cx)
                }
            });
        })
        .detach();
    }

    /// The kept recording goes (thrown away, or sent as words instead).
    fn discard_recording(&mut self) {
        if let Some((r, _)) = self.recording.take() {
            self.disk.blocking(move || {
                let _ = std::fs::remove_file(&r.path);
            });
        }
    }

    /// The recording goes out (the audio, or the transcript as the person edited it) or is thrown away.
    pub(super) fn stop_voice(
        &mut self,
        purpose: VoiceFor,
        send: bool,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let secs = self
            .voice_started
            .take()
            .map(|t| t.elapsed().as_secs() as u32)
            .unwrap_or(0)
            .max(1);
        let audio = core.platform.audio.clone();
        let kept = self.recording.take();
        if !send || text.is_some() {
            // Thrown away, or the person corrected the transcript: the words go, the audio does not.
            match kept {
                Some((r, _)) => self.disk.blocking(move || {
                    let _ = std::fs::remove_file(&r.path);
                }),
                None => {
                    cx.spawn(async move |_, _| {
                        let _ = hz_core::rt::on_rt(async move { audio.cancel().await }).await;
                    })
                    .detach();
                }
            }
            if let (true, Some(text)) = (send, text) {
                self.voice_text(purpose, text, secs, cx);
            }
            return;
        }
        let api = core.api.clone();
        cx.spawn(async move |this, cx| {
            let rec: Result<(Recording, String), String> = match kept {
                Some(k) => Ok(k),
                None => hz_core::rt::on_rt(async move { audio.stop().await })
                    .await
                    .map(|r| (r, new_group_id()))
                    .map_err(|e| fmt::capitalize(&e.message)),
            };
            let (rec, gid) = match rec {
                Ok(r) => r,
                Err(msg) => {
                    let _ = this.update(cx, |a, cx| {
                        a.stores.capture.update(cx, |c, cx| c.voice_failed(msg, cx))
                    });
                    return;
                }
            };
            let path = rec.path.clone();
            let bytes = blocking(move || std::fs::read(&path).unwrap_or_default()).await;
            let secs = ((rec.duration_ms / 1000) as u32).max(1);
            // The recording goes away only once the server has it.
            let gone = |rec: &Recording| {
                let path = rec.path.clone();
                async move {
                    blocking(move || {
                        let _ = std::fs::remove_file(path);
                    })
                    .await
                }
            };
            if purpose == VoiceFor::NewDraft {
                let res = api
                    .upload(
                        pb::SubmitVoiceRequest {
                            audio: bytes.into(),
                            mime: rec.mime.clone(),
                            client_group_id: gid.clone(),
                        },
                        |c, r| async move { c.capture().submit_voice(r).await },
                    )
                    .await;
                if res.is_ok() {
                    gone(&rec).await;
                }
                let _ = this.update(cx, |a, cx| match res {
                    Ok(r) => {
                        a.said(&r.transcript, secs);
                        if let Some(d) = r.draft {
                            a.upsert(d);
                        }
                        a.publish(cx);
                        a.stores.capture.update(cx, |c, cx| c.voice_done(cx));
                    }
                    Err(e) => {
                        a.report(&e, cx);
                        a.recording = Some((rec, gid));
                        a.stores
                            .capture
                            .update(cx, |c, cx| c.voice_send_failed(e.message, cx))
                    }
                });
                return;
            }
            let res = api
                .upload(
                    pb::TranscribeRequest {
                        audio: bytes.into(),
                        mime: rec.mime.clone(),
                    },
                    |c, r| async move { c.capture().transcribe(r).await },
                )
                .await;
            if res.is_ok() {
                gone(&rec).await;
            }
            let _ = this.update(cx, |a, cx| match res {
                Ok(t) if !t.text.trim().is_empty() => a.voice_text(purpose, t.text, secs, cx),
                Ok(_) => a.stores.capture.update(cx, |c, cx| {
                    c.voice_failed(
                        t!(
                            "Не расслышал ни слова — попробуй ещё раз.",
                            "Didn't catch a word — try again."
                        )
                        .into(),
                        cx,
                    )
                }),
                Err(e) => {
                    a.report(&e, cx);
                    a.recording = Some((rec, gid));
                    a.stores
                        .capture
                        .update(cx, |c, cx| c.voice_send_failed(e.message, cx))
                }
            });
        })
        .detach();
    }

    /// What was said, where the recording was for: a new draft, a correction, an edit, a receipt fix, a recipe.
    fn voice_text(&mut self, purpose: VoiceFor, text: String, secs: u32, cx: &mut Context<Self>) {
        self.said(&text, secs);
        match purpose {
            VoiceFor::NewDraft => {
                self.submit_text(text, None, cx);
            }
            VoiceFor::Amend { id } => {
                let version = self.inbox.drafts.get(&id).map(|d| d.version).unwrap_or(0);
                self.stores
                    .capture
                    .update(cx, |c, cx| c.amend(id, version, text, Some(secs), cx));
            }
            VoiceFor::EditMeal { id } => {
                self.stores
                    .meals
                    .update(cx, |m, cx| m.edit_with_text(id, text, cx));
            }
            VoiceFor::FixReceipts { id } => {
                let ids = match id {
                    Some(id) => vec![id],
                    None => self
                        .stores
                        .receipts
                        .read(cx)
                        .receipts()
                        .iter()
                        .map(|r| r.id)
                        .collect(),
                };
                self.stores
                    .receipts
                    .update(cx, |r, cx| r.fix_by_text(ids, text, cx));
            }
            VoiceFor::Recipe => {
                self.stores
                    .recipe
                    .update(cx, |r, cx| r.say(&text, Some(secs), cx));
            }
        }
        self.stores.capture.update(cx, |c, cx| c.voice_done(cx));
    }

    // ------------------------------------------------ meals (S21, S22)

    pub(super) fn load_meal(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(core, diary.get_meal(pb::GetMealRequest { meal_id: id }));
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(m) = r.meal {
                    let meal = map::meal(&m, &tz, a.written_to_health(m.id));
                    a.stores.meals.update(cx, |s, cx| s.set_meal(meal, cx));
                }
            }
            // S21 says why, with «Повторить» (its skeleton would wait for ever).
            Err(e) => {
                let err = map::load_error(&e);
                a.stores
                    .meals
                    .update(cx, |s, cx| s.load_failed(id, err, cx));
            }
        });
    }

    fn meal_saved(
        &mut self,
        id: i64,
        res: Result<pb::UpdateMealResponse, hz_core::api::ApiError>,
        cx: &mut Context<Self>,
    ) {
        let tz = self.tz();
        match res {
            Ok(r) => {
                if let Some(m) = r.meal {
                    let meal = map::meal(&m, &tz, self.written_to_health(m.id));
                    // A past day under «Сегодня» (or the day it moved from) is asked again.
                    let day = meal.day;
                    self.stores
                        .history
                        .update(cx, |h, cx| h.meal_changed(id, Some(day), cx));
                    self.stores.meals.update(cx, |s, cx| s.set_meal(meal, cx));
                }
                self.load_today(cx);
                self.health_sync(cx);
            }
            Err(e) => {
                self.error(e.message, cx);
                self.load_meal(id, cx);
                self.load_today(cx);
            }
        }
    }

    /// S22 «Сохранить» / «Убрать из приёма»: the items as the meal store has them now.
    pub(super) fn update_meal_items(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let Some(meal) = self.stores.meals.read(cx).meal(id).cloned() else {
            return;
        };
        let req = pb::UpdateMealRequest {
            meal_id: id,
            description: String::new(),
            eaten_at: None,
            items: map::meal_items_pb(&meal),
            items_set: true,
        };
        let fut = rpc!(core, diary.update_meal(req));
        self.call(cx, fut, move |a, res, cx| a.meal_saved(id, res, cx));
    }

    pub(super) fn update_meal_time(
        &mut self,
        id: i64,
        day: Date,
        at: Clock,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let Some(ms) = map::instant(day, at, &self.tz()) else {
            return;
        };
        let req = pb::UpdateMealRequest {
            meal_id: id,
            eaten_at: Some(to_proto(ms)),
            ..Default::default()
        };
        let fut = rpc!(core, diary.update_meal(req));
        self.call(cx, fut, move |a, res, cx| a.meal_saved(id, res, cx));
    }

    /// S21's composer: `EditMealWithText` → an EDIT draft («Сохранить правку»).
    pub(super) fn edit_meal(&mut self, id: i64, text: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let req = pb::EditMealWithTextRequest { meal_id: id, text };
        let fut = rpc!(core, capture.edit_meal_with_text(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(d) = r.draft {
                    let draft_id = d.id;
                    a.upsert(d);
                    a.stores
                        .meals
                        .update(cx, |m, cx| m.set_edit_draft(id, Some(draft_id), cx));
                }
                a.publish(cx);
            }
            Err(e) => {
                a.stores
                    .meals
                    .update(cx, |m, cx| m.set_edit_draft(id, None, cx));
                a.error(e.message, cx);
            }
        });
    }

    /// Sent when the undo window of «Удалить приём» ended.
    /// `day` is the meal's day, read before the meals store dropped it.
    pub(super) fn delete_meal(&mut self, id: i64, day: Option<Date>, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            diary.delete_meal(pb::DeleteMealRequest { meal_id: id })
        );
        self.call(cx, fut, move |a, res, cx| {
            if let Err(e) = res {
                a.error(e.message, cx);
            }
            a.stores
                .history
                .update(cx, |h, cx| h.meal_changed(id, day, cx));
            a.load_today(cx);
            a.health_sync(cx);
        });
    }

    // ------------------------------------------------ receipts (S29, S30)

    pub(super) fn load_receipts(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            receipts.list_receipts(pb::ListReceiptsRequest {
                days: 30,
                limit: 50
            })
        );
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let list = r.receipts.iter().map(|x| map::receipt(x, &tz)).collect();
                a.stores
                    .receipts
                    .update(cx, |s, cx| s.set_receipts(list, cx));
            }
            Err(e) => {
                a.stores.receipts.update(cx, |s, cx| {
                    s.loading = false;
                    cx.notify();
                });
                a.error(e.message, cx);
            }
        });
    }

    pub(super) fn load_receipt(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            receipts.get_receipt(pb::GetReceiptRequest { receipt_id: id })
        );
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(x) = r.receipt {
                    let v = map::receipt(&x, &tz);
                    a.stores.receipts.update(cx, |s, cx| s.set_receipt(v, cx));
                }
            }
            Err(e) => a.error(e.message, cx),
        });
    }

    pub(super) fn fix_receipts(&mut self, ids: Vec<i64>, text: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let req = pb::FixReceiptsByTextRequest {
            receipt_ids: ids.clone(),
            text,
        };
        let fut = rpc!(core, receipts.fix_receipts_by_text(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let msg = if r.message.trim().is_empty() {
                    if r.not_a_fix {
                        t!(
                            "Не нашёл, что поправить: напиши, какая строка и что в ней не так.",
                            "Found nothing to fix: say which line and what's wrong with it."
                        )
                        .to_string()
                    } else {
                        tf!(
                            "Поправил {}",
                            "Fixed {}",
                            fmt::count(
                                r.fixes.len() as i64,
                                fmt::forms(["строку", "строки", "строк"], ["line", "lines"])
                            )
                        )
                    }
                } else {
                    map::clean(&r.message)
                };
                for id in &ids {
                    a.load_receipt(*id, cx);
                }
                a.stores.receipts.update(cx, |s, cx| s.fixed(&msg, cx));
            }
            Err(e) => {
                a.stores.receipts.update(cx, |s, cx| {
                    s.fixing = false;
                    cx.notify();
                });
                a.error(e.message, cx);
            }
        });
    }

    pub(super) fn edit_receipt_item(
        &mut self,
        id: i64,
        line: i32,
        name: Option<String>,
        not_food: bool,
        per_100g: Option<Per100>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let req = pb::EditReceiptItemRequest {
            receipt_id: id,
            line_no: line,
            name: name.unwrap_or_default(),
            not_food,
            per_100g: per_100g.map(|p| pb::Macros {
                kcal: p.kcal,
                protein_g: p.protein,
                fat_g: p.fat,
                carbs_g: p.carbs,
                fiber_g: 0.,
            }),
            per_100g_set: per_100g.is_some(),
        };
        let fut = rpc!(core, receipts.edit_receipt_item(req));
        self.call(cx, fut, move |a, res, cx| {
            if let Err(e) = res {
                a.error(e.message, cx);
                a.load_receipt(id, cx);
            }
        });
    }

    pub(super) fn delete_receipt(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            receipts.delete_receipt(pb::DeleteReceiptRequest { receipt_id: id })
        );
        self.call(cx, fut, |a, res, cx| {
            if let Err(e) = res {
                a.error(e.message, cx);
                a.load_receipts(cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_for_the_person() {
        let off = hz_core::api::ApiError::from_status(&hz_core::api::Status::unavailable(
            "transport error",
        ));
        assert!(text_back_message(&off).starts_with("Нет связи — текст не ушёл"));
        let refused = hz_core::api::ApiError::new(
            hz_core::api::Code::InvalidArgument,
            "Слишком длинный текст.",
        );
        assert_eq!(
            text_back_message(&refused),
            "Слишком длинный текст. Текст сохранён."
        );
        assert_ne!(new_group_id(), new_group_id());
        let e = CaptureError::Platform(hz_core::platform::PlatformError::unavailable("камеры нет"));
        assert_eq!(capture_message(&e), "Камеры нет");
        assert_eq!(
            capture_message(&CaptureError::Empty),
            "Нечего отправлять: фото не нашлись"
        );
    }
}
