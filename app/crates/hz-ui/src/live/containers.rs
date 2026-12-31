//! The person's water containers for real (ADR-0005): one worker on the core's runtime takes the screens' writes
//! in order, puts them into `containers.json` and sends the queue (`hz_core::containers::run`); every batch hands
//! the file back to the store with the newest write it holds. The editor's photo: the camera or the picker, a copy
//! kept in the data directory, `UploadPhoto` (hint CONTAINER), then `AnalyzeContainerPhoto` with the AI's time.
//! Offline the photo stays a file and goes with the container's creation later.

use std::time::Duration;

use futures::{StreamExt as _, channel::mpsc};
use gpui::Context;
use hz_core::{
    api::{ApiError, Code},
    containers::{self as core, Crop, Job, Kind, Outcome, PhotoRef},
    pb,
    platform::ErrorCode,
    time::now_ms,
};

use super::LiveApp;
use crate::{
    components::chips::Confidence,
    icons::Ic,
    screens::water::containers::{Look, Suggestion, WaterIntent},
};

/// The AI's look at a container photo (the server waits ≤ 45 s for the model).
const ANALYZE_TIMEOUT: Duration = Duration::from_secs(60);

/// The worker's end the app sends to.
pub(crate) type Jobs = mpsc::UnboundedSender<Job>;

/// The AI's reading of a photo as the editor takes it.
pub(crate) fn suggestion_of(s: &pb::ContainerSuggestion) -> Suggestion {
    let confidence = match pb::Confidence::try_from(s.volume_confidence)
        .unwrap_or(pb::Confidence::Unspecified)
    {
        pb::Confidence::High => Some(Confidence::High),
        pb::Confidence::Medium => Some(Confidence::Medium),
        pb::Confidence::Low => Some(Confidence::Low),
        pb::Confidence::Unspecified => None,
    };
    let volume = s.volume_ml;
    Suggestion {
        name: core::clip_name(&super::map::clean(&s.name)),
        volume_ml: if (core::MIN_VOLUME_ML..=core::MAX_VOLUME_ML).contains(&volume) {
            volume
        } else {
            0
        },
        kind: Kind::from_pb(s.kind),
        features: super::map::clean(&s.features)
            .chars()
            .take(core::MAX_FEATURES)
            .collect(),
        crop: Crop::from_pb(s.crop.as_ref()),
        confidence,
        basis: super::map::clean(&s.volume_basis),
        note: super::map::clean(&s.note),
        same_as: s.same_as_container_id,
    }
}

/// What the editor says when the AI's look failed.
fn look_of_error(e: &ApiError) -> Look {
    if e.has_reason(pb::Reason::ConsentRequired) {
        Look::NoConsent
    } else if e.is_offline() && !e.human {
        Look::Offline
    } else {
        Look::Failed(e.message.clone())
    }
}

impl LiveApp {
    /// The worker of containers, started once per core: its outcomes go to the store.
    fn container_jobs(&mut self, cx: &mut Context<Self>) -> Option<Jobs> {
        if let Some(tx) = &self.container_jobs {
            return Some(tx.clone());
        }
        let core = self.core()?;
        let (tx, mut rx) = mpsc::unbounded::<Job>();
        let (done_tx, mut done_rx) = mpsc::unbounded::<Outcome>();
        let api = core.api.clone();
        let store = core.store.clone();
        hz_core::rt::rt().spawn(async move {
            while let Some(first) = rx.next().await {
                let mut jobs = vec![first];
                while let Ok(j) = rx.try_recv() {
                    jobs.push(j);
                }
                let out = core::run(&api, &store, jobs, now_ms()).await;
                if done_tx.unbounded_send(out).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(out) = done_rx.next().await {
                if this.update(cx, |a, cx| a.containers_done(out, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.container_jobs = Some(tx.clone());
        Some(tx)
    }

    fn container_job(&mut self, job: Job, cx: &mut Context<Self>) {
        if let Some(tx) = self.container_jobs(cx) {
            let _ = tx.unbounded_send(job);
        }
    }

    /// The list is wanted (S31 or S43 opened, the app back in front, the network back): the queue goes out and
    /// the list is read again when it changed.
    pub(super) fn refresh_containers(&mut self, cx: &mut Context<Self>) {
        if self.stores.containers.read(cx).supported && self.signed_in() {
            self.container_job(Job::Refresh, cx);
        }
    }

    /// A new account in the app: its cached list first, then the server's.
    pub(super) fn load_containers(&mut self, cx: &mut Context<Self>) {
        if self.stores.containers.read(cx).supported {
            self.container_job(Job::Refresh, cx);
        }
    }

    fn containers_done(&mut self, out: Outcome, cx: &mut Context<Self>) {
        if let Some(e) = &out.report.stopped {
            log::info!(
                "live: containers wait ({:?} {:?}), {} queued",
                e.code,
                e.reason,
                out.state.outbox.len()
            );
        }
        if let Some(e) = &out.error {
            log::info!("live: ListContainers failed: {:?}", e.code);
        }
        let stale = out.report.stale;
        let refused = out.report.refused.clone();
        self.stores
            .containers
            .update(cx, |c, cx| c.set_state(out.state, out.persisted, cx));
        if stale {
            self.info(
                Ic::RefreshCw,
                t!(
                    "Ёмкость поменяли на другом устройстве — показываю новую",
                    "The container was changed on another device — showing the new one"
                ),
                cx,
            );
        } else if let Some(m) = refused.into_iter().next() {
            self.error(m, cx);
        }
    }

    pub(super) fn water_intent(&mut self, w: WaterIntent, cx: &mut Context<Self>) {
        match w {
            WaterIntent::Pour {
                ml,
                container_id,
                fraction,
            } => self.add_water_from(ml, container_id, fraction, cx),
            WaterIntent::LoadContainers => self.refresh_containers(cx),
            WaterIntent::Write { n, op } => self.container_job(Job::Write(n, op), cx),
            WaterIntent::Photo { camera, seq, ai } => self.container_photo(camera, seq, ai, cx),
            WaterIntent::Analyze { seq, photo } => match photo {
                PhotoRef::Key(key) => self.analyze_container(seq, key, cx),
                PhotoRef::Local(path) => self.upload_container_photo(seq, path, true, cx),
                PhotoRef::None => {}
            },
        }
    }

    /// The camera or the picker; the photo is kept in the data directory, shown at once, then uploaded.
    fn container_photo(&mut self, camera: bool, seq: u64, ai: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let photos = core.platform.photos.clone();
        let store = core.store.clone();
        cx.spawn(async move |this, cx| {
            let shot = hz_core::rt::on_rt(async move {
                let item = if camera {
                    photos.capture().await.map(Some)
                } else {
                    photos.pick(1).await.map(|v| v.into_iter().next())
                };
                match item {
                    Ok(Some(im)) => {
                        let kept = core::keep_photo(&store, &im.path);
                        let _ = std::fs::remove_file(&im.path);
                        Some(kept.map_err(|e| e.to_string()))
                    }
                    Ok(None) => None,
                    Err(e) if e.code == ErrorCode::Cancelled => None,
                    Err(e) => Some(Err(e.to_string())),
                }
            })
            .await;
            let _ = this.update(cx, |a, cx| match shot {
                None => {}
                Some(Err(e)) => {
                    log::warn!("live: the container photo was not taken: {e}");
                    a.error(
                        t!(
                            "Фото не получилось — попробуй ещё раз",
                            "The photo didn't work — try again"
                        ),
                        cx,
                    );
                }
                Some(Ok(path)) => {
                    let preview = super::photos::file_key(&path);
                    a.stores.containers.update(cx, |c, cx| {
                        c.photo_ready(
                            seq,
                            preview,
                            PhotoRef::Local(path.clone()),
                            if ai { Look::Uploading } else { Look::NoConsent },
                            cx,
                        )
                    });
                    a.upload_container_photo(seq, path, ai, cx);
                }
            });
        })
        .detach();
    }

    /// `UploadPhoto` of the editor's photo; then, with the consent, the AI's look.
    fn upload_container_photo(
        &mut self,
        seq: u64,
        path: std::path::PathBuf,
        ai: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let fut = async move {
            let req = core::upload_request(&path, pb::DraftOrigin::Camera)
                .map_err(|e| ApiError::new(Code::Internal, e.to_string()))?;
            api.upload(req, |c, r| async move { c.capture().upload_photo(r).await })
                .await
        };
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let key = r.photo.map(|p| p.key).unwrap_or_default();
                if key.is_empty() {
                    return;
                }
                a.stores
                    .containers
                    .update(cx, |c, cx| c.photo_uploaded(seq, key.clone(), cx));
                if ai {
                    a.analyze_container(seq, key, cx);
                } else {
                    a.stores
                        .containers
                        .update(cx, |c, cx| c.analysis(seq, Look::NoConsent, None, cx));
                }
            }
            Err(e) => {
                // The file stays: saving queues the container with it, the upload is tried again then.
                let look = if e.is_retryable() {
                    Look::Offline
                } else {
                    Look::Failed(e.message.clone())
                };
                a.stores
                    .containers
                    .update(cx, |c, cx| c.analysis(seq, look, None, cx));
            }
        });
    }

    /// `AnalyzeContainerPhoto`: the suggestion fills the editor.
    fn analyze_container(&mut self, seq: u64, key: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        self.stores
            .containers
            .update(cx, |c, cx| c.analysis(seq, Look::Looking, None, cx));
        let api = core.api.clone();
        let fut = async move {
            api.call(
                Some(ANALYZE_TIMEOUT),
                pb::AnalyzeContainerPhotoRequest { photo_key: key },
                |c, r| async move { c.water().analyze_container_photo(r).await },
            )
            .await
        };
        self.call(cx, fut, move |a, res, cx| {
            let (look, s) = match res {
                Ok(r) => match r.suggestion {
                    Some(s) if s.is_container => (Look::Done, Some(suggestion_of(&s))),
                    Some(s) => (Look::NotContainer(super::map::clean(&s.note)), None),
                    None => (Look::Failed(String::new()), None),
                },
                Err(e) => (look_of_error(&e), None),
            };
            a.stores
                .containers
                .update(cx, |c, cx| c.analysis(seq, look, s, cx));
        });
    }

    /// `AddWater` from a container (ADR-0005): `ml` is what is logged, the container a label.
    pub(super) fn add_water_from(
        &mut self,
        ml: i32,
        container_id: i64,
        fraction: f64,
        cx: &mut Context<Self>,
    ) {
        self.add_water_req(
            pb::AddWaterRequest {
                ml: ml.clamp(10, 5000),
                drunk_at: None,
                source: pb::DataSource::Manual as i32,
                external_id: String::new(),
                container_id,
                // A share the server does not take is «not said»: the ml go with the container's name.
                fraction: if (core::MIN_FRACTION..=core::MAX_FRACTION).contains(&fraction) {
                    fraction
                } else {
                    0.
                },
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suggestion_is_checked_before_it_fills_the_editor() {
        let s = suggestion_of(&pb::ContainerSuggestion {
            is_container: true,
            name: "Очень длинное название зелёной бутылки для воды из спортзала".into(),
            volume_ml: 9000,
            kind: pb::ContainerKind::Bottle as i32,
            features: "x".repeat(500),
            crop: Some(pb::NormRect {
                x: 0.9,
                y: 0.,
                w: 0.5,
                h: 1.,
            }),
            volume_confidence: pb::Confidence::High as i32,
            volume_basis: "на дне выбито 750 ml".into(),
            note: String::new(),
            same_as_container_id: 12,
        });
        assert_eq!(s.name, "Очень длинное название зелёной бутылки");
        assert_eq!(s.volume_ml, 0, "out of 30..5000: not a volume");
        assert_eq!(s.kind, Kind::Bottle);
        assert_eq!(s.features.chars().count(), core::MAX_FEATURES);
        assert_eq!(s.crop, None);
        assert_eq!(s.confidence, Some(Confidence::High));
        assert_eq!(s.same_as, 12);
    }

    #[test]
    fn a_failed_look_says_why() {
        let consent = ApiError {
            reason: pb::Reason::ConsentRequired,
            ..ApiError::new(Code::FailedPrecondition, "нужно согласие")
        };
        assert_eq!(look_of_error(&consent), Look::NoConsent);
        assert_eq!(
            look_of_error(&ApiError {
                human: false,
                ..ApiError::new(Code::Unavailable, "transport error")
            }),
            Look::Offline
        );
        assert!(matches!(
            look_of_error(&ApiError {
                human: true,
                ..ApiError::new(Code::Unavailable, "ИИ не ответил")
            }),
            Look::Failed(_)
        ));
    }
}
