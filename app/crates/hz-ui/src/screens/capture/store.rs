//! The state of capture and correction (DESIGN.md S16, S19, S20): the add sheet's suggestion, the recorder of
//! «Наговорить» and of the composers' mic, and what S16 shows of a draft beyond its card: the correction thread,
//! the receipt footnote, the split over days, a changed time.
//!
//! Everything the person does goes out as an [`Intent`]; the core answers by filling this store
//! ([`CaptureStore::set_detail`], [`CaptureStore::ai_replied`], [`CaptureStore::set_transcript`],
//! [`CaptureStore::voice_done`], [`CaptureStore::sent`]).
//!
//! The recorder follows the session exactly: `StartVoice` when it starts, `PauseVoice` when it stops but keeps the
//! audio (the transcript is being corrected, a limit was reached), `StopVoice` when it is sent or thrown away. A
//! session ends with the screen or sheet it belongs to ([`CaptureStore::abandon`]): nothing records once its UI
//! is gone.

use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, Context, Entity, Task};
use hz_core::platform::Haptic;
use jiff::civil::Date;

use crate::{
    design::TOAST_INFO,
    fmt::Clock,
    icons::Ic,
    stores::{Backend, Intent, Toasts, VoiceFor},
};

/// One turn of a correction (`DraftTurn`).
#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    /// The person: typed, or said (`voice_secs` long: the bubble says «голосом · 0:03»).
    Me {
        text: String,
        voice_secs: Option<u32>,
    },
    /// The AI's reply, in the app's voice.
    Ai { text: String },
}

/// What S16 shows of a draft beyond its card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DraftDetail {
    pub thread: Vec<Turn>,
    /// «по чеку «Mix Markt», 22 дек — «Бородинский», 400 г» for the item marked ¹.
    pub footnote: Option<String>,
    /// 0 or 1: one meal; 2..14: spread over that many days (`Draft.split_days`).
    pub split_days: u32,
    /// «Изменить время»: the day and time the draft will be saved with.
    pub eaten_at: Option<(Date, Clock)>,
    /// The AI re-runs after the person's last turn: the items fade, the AI bubble says «Пересчитываю…», the
    /// buttons wait.
    pub recounting: bool,
}

/// «Повторить: как вчера утром» — «Овсянка с черникой и кофе · 376 ккал».
#[derive(Clone, Debug, PartialEq)]
pub struct Repeat {
    pub meal_id: i64,
    /// «как вчера утром».
    pub when: String,
    pub title: String,
    pub kcal: i64,
}

/// Where the recorder is.
#[derive(Clone, Debug, PartialEq)]
pub enum VoicePhase {
    Idle,
    /// First use: the microphone primer.
    Primer,
    Recording,
    /// Stopped: the transcript can be corrected before it goes out.
    Editing,
    /// Gone out; the sheet closes when the core confirms.
    Sending,
    /// The recorder or the server failed (the message is for the person).
    Failed(String),
}

/// A recording session.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub purpose: VoiceFor,
    pub phase: VoicePhase,
    /// Seconds recorded.
    pub seconds: u32,
    /// Levels 0..1 of the last samples, oldest first (one bar each).
    pub levels: Vec<f32>,
    /// The live transcript from the server; editable once the recording stops.
    pub transcript: String,
    /// The person changed the transcript: it goes out as text, not as audio.
    pub edited: bool,
    /// The upload failed and the core kept the recording: «Отправить» sends it again (nothing said is lost).
    pub kept: bool,
}

impl Voice {
    fn new(purpose: VoiceFor, phase: VoicePhase) -> Self {
        Self {
            purpose,
            phase,
            seconds: 0,
            levels: vec![],
            transcript: String::new(),
            edited: false,
            kept: false,
        }
    }

    /// «Отправить» can go: a recording runs or stopped, or a kept one waits for another try.
    pub fn can_resend(&self) -> bool {
        matches!(self.phase, VoicePhase::Recording | VoicePhase::Editing)
            || (self.kept && matches!(self.phase, VoicePhase::Failed(_)))
    }

    /// «0:06».
    pub fn clock(&self) -> String {
        format!("{}:{:02}", self.seconds / 60, self.seconds % 60)
    }
}

/// The server's limit for one recording.
pub const VOICE_MAX: Duration = Duration::from_secs(15 * 60);
/// Recording stops by itself after this long without a sound.
pub const VOICE_SILENCE: Duration = Duration::from_secs(120);
/// A level below this is silence.
const SILENT: f32 = 0.02;
/// The meter keeps this many bars.
pub const LEVELS_KEPT: usize = 64;
/// One bar of the meter per this many milliseconds (two samples of the ticker).
const BAR_MS: u64 = 200;
const TICK_MS: u64 = 100;

/// Where the meter's level comes from: the platform's recorder, or a stand-in on a shell without a microphone.
pub type LevelSource = Rc<dyn Fn(&App) -> f32>;

fn platform_level() -> LevelSource {
    Rc::new(|cx: &App| {
        crate::platform::platform(cx)
            .map(|p| p.audio.level())
            .unwrap_or(0.)
    })
}

pub struct CaptureStore {
    pub repeat: Option<Repeat>,
    /// The Android `play` flavor: no library scan, photos come through «Поделиться».
    pub play_flavor: bool,
    /// The microphone primer was shown (first use of voice).
    pub mic_primer_seen: bool,
    /// The text sheet's words and its «другое время» (kept while the time sheet is open over it).
    pub text: String,
    pub text_when: Option<(Date, Clock)>,
    /// «Поправить» on a card opens S16 with its composer focused: the draft whose S16 takes the focus when it
    /// opens.
    focus_composer: Option<i64>,
    voice: Option<Voice>,
    details: HashMap<i64, DraftDetail>,
    level: LevelSource,
    started: Option<Instant>,
    last_sound: Option<Instant>,
    _ticker: Option<Task<()>>,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl CaptureStore {
    pub fn new(backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            repeat: None,
            play_flavor: false,
            mic_primer_seen: false,
            text: String::new(),
            text_when: None,
            focus_composer: None,
            voice: None,
            details: HashMap::new(),
            level: platform_level(),
            started: None,
            last_sound: None,
            _ticker: None,
            backend,
            toasts,
        }
    }

    pub fn send(&mut self, intent: Intent, cx: &mut Context<Self>) {
        self.backend.send(intent, cx);
    }

    /// «Отправил — черновик появится в «Нашлось»»: something went out that will come back as a draft.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.toasts.update(cx, |t, cx| {
            t.show(
                Ic::Check,
                t!(
                    "Отправил — черновик появится в «Нашлось»",
                    "Sent — the draft will show up in Found"
                ),
                None,
                Some(TOAST_INFO),
                false,
                cx,
            );
        });
    }

    /// Photos taken, picked or shared by hand joined the draft of their meal (ADR-0004 §5): «Добавил к обеду ·
    /// 13:05 — Отдельно» (to a saved meal: «Добавил к записанному обеду · 13:05»); «Отдельно» splits them off
    /// into a draft of their own.
    pub fn joined(
        &mut self,
        draft: i64,
        join_id: String,
        meal: crate::model::MealType,
        at: Clock,
        saved: bool,
        cx: &mut Context<Self>,
    ) {
        let (to, time) = (
            if saved {
                meal.to_saved_word()
            } else {
                meal.to_word()
            },
            at.list(),
        );
        let text = tf!("Добавил к {to} · {time}", "Added to {to} · {time}");
        let backend = self.backend.clone();
        let act = crate::stores::ToastAction {
            label: t!("Отдельно", "Separate").into(),
            run: Rc::new(move |_, cx| {
                backend.send(
                    Intent::DetachPhotos {
                        id: draft,
                        join_id: join_id.clone(),
                    },
                    cx,
                )
            }),
        };
        self.toasts.update(cx, |t, cx| {
            t.show(
                Ic::Images,
                text,
                Some(act),
                Some(crate::design::UNDO_ONE),
                true,
                cx,
            );
        });
    }

    /// A message for the person, without an action (an error stays until tapped).
    pub fn tell(&mut self, ic: Ic, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let text = text.into();
        self.toasts.update(cx, |t, cx| {
            t.show(
                ic,
                text,
                None,
                if error { None } else { Some(TOAST_INFO) },
                false,
                cx,
            );
        });
    }

    // ------------------------------------------------ the text sheet (S19)

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        if self.text != text {
            self.text = text;
            cx.notify();
        }
    }

    pub fn set_text_when(&mut self, when: Option<(Date, Clock)>, cx: &mut Context<Self>) {
        self.text_when = when;
        cx.notify();
    }

    /// `SubmitText` did not go out: the words and their time come back into the text sheet (unless the person
    /// has started new ones meanwhile), for «Отправить» again.
    pub fn text_failed(
        &mut self,
        text: String,
        when: Option<(Date, Clock)>,
        cx: &mut Context<Self>,
    ) {
        if self.text.trim().is_empty() {
            self.text = text;
            self.text_when = when;
            cx.notify();
        }
    }

    /// «Отправить»: `SubmitText`; the words and the time are cleared. False when there is nothing to send.
    pub fn submit_text(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.text.trim().to_string();
        if text.is_empty() {
            return false;
        }
        let eaten_at = self.text_when.take();
        self.text.clear();
        cx.notify();
        self.backend.send(Intent::SubmitText { text, eaten_at }, cx);
        self.sent(cx);
        true
    }

    // ------------------------------------------------ drafts (S16)

    /// The next S16 of draft `id` opens with its composer focused («Поправить», «Это еда», «Ещё» on a card).
    pub fn focus_composer_of(&mut self, id: i64) {
        self.focus_composer = Some(id);
    }

    /// S16 of draft `id` opens: whether it should focus its composer (asked once).
    pub fn take_focus_composer(&mut self, id: i64) -> bool {
        self.focus_composer.take_if(|d| *d == id).is_some()
    }

    pub fn detail(&self, id: i64) -> Option<&DraftDetail> {
        self.details.get(&id)
    }

    /// The core's view of a draft's thread, footnote and split (`Draft.thread`, `split_days`).
    pub fn set_detail(&mut self, id: i64, detail: DraftDetail, cx: &mut Context<Self>) {
        self.details.insert(id, detail);
        cx.notify();
    }

    pub fn forget(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.details.remove(&id).is_some() {
            cx.notify();
        }
    }

    /// A correction in words (typed, or the transcript of `voice_secs` of speech): `AmendDraft`; the AI re-runs.
    pub fn amend(
        &mut self,
        id: i64,
        version: i32,
        text: String,
        voice_secs: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let d = self.details.entry(id).or_default();
        d.thread.push(Turn::Me {
            text: text.clone(),
            voice_secs,
        });
        d.recounting = true;
        cx.notify();
        self.backend
            .send(Intent::AmendDraft { id, version, text }, cx);
    }

    /// The AI's answer to the last correction arrived with the new version of the draft.
    pub fn ai_replied(&mut self, id: i64, text: String, cx: &mut Context<Self>) {
        let d = self.details.entry(id).or_default();
        if !text.trim().is_empty() {
            d.thread.push(Turn::Ai { text });
        }
        d.recounting = false;
        cx.notify();
    }

    /// The AI could not take the correction: the draft stays as it was.
    pub fn amend_failed(&mut self, id: i64, message: &str, cx: &mut Context<Self>) {
        if let Some(d) = self.details.get_mut(&id) {
            d.recounting = false;
        }
        cx.notify();
        self.tell(Ic::CircleX, message.to_string(), true, cx);
    }

    /// «Разбить на дни»: `SetDraftSplit`.
    pub fn split(&mut self, id: i64, version: i32, days: u32, cx: &mut Context<Self>) {
        let days = days.clamp(1, 14);
        self.details.entry(id).or_default().split_days = days;
        cx.notify();
        self.backend
            .send(Intent::SetDraftSplit { id, version, days }, cx);
    }

    /// «Изменить время».
    pub fn set_time(
        &mut self,
        id: i64,
        version: i32,
        day: Date,
        at: Clock,
        cx: &mut Context<Self>,
    ) {
        self.details.entry(id).or_default().eaten_at = Some((day, at));
        cx.notify();
        self.backend.send(
            Intent::SetDraftTime {
                id,
                version,
                day,
                at,
            },
            cx,
        );
    }

    // ------------------------------------------------ the recorder (S20, the composers' mic)

    pub fn voice(&self) -> Option<&Voice> {
        self.voice.as_ref()
    }

    /// The mic was tapped: the primer on first use, else recording starts.
    pub fn open_voice(&mut self, purpose: VoiceFor, cx: &mut Context<Self>) {
        if !self.mic_primer_seen {
            self.voice = Some(Voice::new(purpose, VoicePhase::Primer));
            cx.notify();
            return;
        }
        self.start_voice(purpose, cx);
    }

    /// S20 opens: its own session goes on (one on its way, the primer), any other gives way to a new one.
    pub fn open_new_draft_voice(&mut self, cx: &mut Context<Self>) {
        match self.voice.as_ref() {
            Some(v) if v.purpose == VoiceFor::NewDraft => {}
            Some(_) => {
                self.cancel_voice(cx);
                self.open_voice(VoiceFor::NewDraft, cx);
            }
            None => self.open_voice(VoiceFor::NewDraft, cx),
        }
    }

    /// The primer's «Разрешить микрофон».
    pub fn allow_mic(&mut self, cx: &mut Context<Self>) {
        self.mic_primer_seen = true;
        let purpose = self
            .voice
            .as_ref()
            .map(|v| v.purpose)
            .unwrap_or(VoiceFor::NewDraft);
        self.start_voice(purpose, cx);
    }

    pub fn start_voice(&mut self, purpose: VoiceFor, cx: &mut Context<Self>) {
        self.voice = Some(Voice::new(purpose, VoicePhase::Recording));
        let now = Instant::now();
        self.started = Some(now);
        self.last_sound = Some(now);
        self.backend.send(Intent::StartVoice { purpose }, cx);
        self._ticker = Some(cx.spawn(async move |this, cx| {
            let mut n: u64 = 0;
            let mut peak: f32 = 0.;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(TICK_MS))
                    .await;
                n += 1;
                let go_on = this
                    .update(cx, |s, cx| s.tick(n, &mut peak, cx))
                    .unwrap_or(false);
                if !go_on {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// One sample of the ticker: the level, the clock, the limits. False when recording ended.
    fn tick(&mut self, n: u64, peak: &mut f32, cx: &mut Context<Self>) -> bool {
        let level = (self.level)(cx).clamp(0., 1.);
        let now = Instant::now();
        let (Some(started), Some(v)) = (self.started, self.voice.as_mut()) else {
            return false;
        };
        if v.phase != VoicePhase::Recording {
            return false;
        }
        *peak = peak.max(level);
        if n.is_multiple_of(BAR_MS / TICK_MS) {
            v.levels.push(*peak);
            if v.levels.len() > LEVELS_KEPT {
                v.levels.remove(0);
            }
            *peak = 0.;
        }
        if level >= SILENT {
            self.last_sound = Some(now);
        }
        v.seconds = now.duration_since(started).as_secs() as u32;
        let silent_too_long = self
            .last_sound
            .is_some_and(|t| now.duration_since(t) >= VOICE_SILENCE);
        if now.duration_since(started) >= VOICE_MAX || silent_too_long {
            // The limit: the recorder stops, the recording waits for «Отправить».
            v.phase = VoicePhase::Editing;
            let purpose = v.purpose;
            crate::platform::haptic(cx, Haptic::Warning);
            cx.notify();
            self.backend.send(Intent::PauseVoice { purpose }, cx);
            return false;
        }
        cx.notify();
        true
    }

    /// Stops recording and keeps the audio: the transcript becomes editable.
    pub fn pause_voice(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.voice.as_mut()
            && v.phase == VoicePhase::Recording
        {
            v.phase = VoicePhase::Editing;
            let purpose = v.purpose;
            self._ticker = None;
            cx.notify();
            self.backend.send(Intent::PauseVoice { purpose }, cx);
        }
    }

    /// «Отправить»: the audio (or the edited transcript) goes out; after a failed upload, the kept recording.
    pub fn send_voice(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.voice.as_mut() else {
            return;
        };
        if !v.can_resend() {
            return;
        }
        v.kept = false;
        let text = v.edited.then(|| v.transcript.trim().to_string());
        if text.as_deref().is_some_and(str::is_empty) {
            return;
        }
        let purpose = v.purpose;
        v.phase = VoicePhase::Sending;
        self._ticker = None;
        cx.notify();
        self.backend.send(
            Intent::StopVoice {
                purpose,
                send: true,
                text,
            },
            cx,
        );
    }

    /// «Заново»: the recording is thrown away and starts again.
    pub fn restart_voice(&mut self, cx: &mut Context<Self>) {
        let purpose = self
            .voice
            .as_ref()
            .map(|v| v.purpose)
            .unwrap_or(VoiceFor::NewDraft);
        self.discard(purpose, cx);
        self.start_voice(purpose, cx);
    }

    /// The screen or sheet of a session of `purpose` is gone (the sheet closed by its scrim or a drag, the screen
    /// popped): the session ends as with «Отмена», unless its recording is already on its way.
    pub fn abandon(&mut self, purpose: VoiceFor, cx: &mut Context<Self>) {
        let mine = self
            .voice
            .as_ref()
            .is_some_and(|v| v.purpose == purpose && v.phase != VoicePhase::Sending);
        if mine {
            self.cancel_voice(cx);
        }
    }

    /// «Отмена» / closing: nothing goes out (a recording kept after a failed upload is thrown away too).
    pub fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.voice.as_ref() {
            let purpose = v.purpose;
            if v.can_resend() {
                self.discard(purpose, cx);
            }
        }
        self.voice = None;
        self._ticker = None;
        cx.notify();
    }

    fn discard(&mut self, purpose: VoiceFor, cx: &mut Context<Self>) {
        self._ticker = None;
        self.backend.send(
            Intent::StopVoice {
                purpose,
                send: false,
                text: None,
            },
            cx,
        );
    }

    /// The person corrected the transcript (Editing).
    pub fn edit_transcript(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(v) = self.voice.as_mut()
            && v.transcript != text
        {
            v.transcript = text;
            v.edited = true;
            cx.notify();
        }
    }

    /// The server's live transcript (ignored once the person edits it).
    pub fn set_transcript(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(v) = self.voice.as_mut()
            && !v.edited
        {
            v.transcript = text;
            cx.notify();
        }
    }

    /// The core took the recording: the session ends (S20 closes, a correction shows in its thread). A new draft
    /// says so in a toast, also when S20 was closed while it was on its way.
    pub fn voice_done(&mut self, cx: &mut Context<Self>) {
        let new_draft = self
            .voice
            .take()
            .is_some_and(|v| v.purpose == VoiceFor::NewDraft);
        self._ticker = None;
        cx.notify();
        if new_draft {
            self.sent(cx);
        }
    }

    pub fn voice_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(v) = self.voice.as_mut() {
            v.phase = VoicePhase::Failed(message);
            v.kept = false;
        }
        self._ticker = None;
        cx.notify();
    }

    /// The upload of a recording failed and the core kept it: the message, and «Отправить» tries again.
    pub fn voice_send_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(v) = self.voice.as_mut() {
            v.phase = VoicePhase::Failed(message);
            v.kept = true;
        }
        self._ticker = None;
        cx.notify();
    }

    /// Another source for the meter (a shell without a microphone shows a stand-in).
    pub fn set_level_source(&mut self, source: LevelSource) {
        self.level = source;
    }

    /// Puts a session in a given state (the gallery and the e2e driver show one without recording).
    pub fn stage_voice(&mut self, voice: Option<Voice>, cx: &mut Context<Self>) {
        self._ticker = None;
        self.started = None;
        self.voice = voice;
        cx.notify();
    }

    /// The board's recording: «0:06» and the transcript so far.
    pub fn staged(purpose: VoiceFor, seconds: u32, levels: Vec<f32>, transcript: &str) -> Voice {
        Voice {
            purpose,
            phase: VoicePhase::Recording,
            seconds,
            levels,
            transcript: transcript.to_string(),
            edited: false,
            kept: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_clock_reads_minutes_and_seconds() {
        let mut v = Voice::new(VoiceFor::NewDraft, VoicePhase::Recording);
        v.seconds = 6;
        assert_eq!(v.clock(), "0:06");
        v.seconds = 75;
        assert_eq!(v.clock(), "1:15");
    }
}
