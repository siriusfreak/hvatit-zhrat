//! UI-free core of «Хватит жрать» (no gpui): runs in the app and in headless background tasks.
//!
//! - `pb`: the gRPC API (`proto/hvatit/v1`, generated at build time)
//! - `rt`: the tokio runtime next to gpui's executor, and `on_rt` to await RPCs from any executor
//! - `platform`: traits of the OS services; `native`: their implementation over app/mobile/BRIDGE.md;
//!   `fake`: desktop/test implementations
//! - `api`: the authenticated gRPC client; `auth`: OIDC authorization code + PKCE with token refresh, or a local
//!   server's invite traded for a device session (ADR-0002 O3)
//! - `server`: which server the app talks to (any compatible instance, ADR-0002 O2): addresses, the probe of
//!   «Свой сервер», what a server says about itself, invite codes and join links
//! - `storage`: small JSON state files in the app's data directory
//! - `photos`: library scan → groups → uploads → drafts (the automatic loop)
//! - `health`: diary ⇄ Apple Health / Health Connect
//! - `reminders`: the local notification plan for the next 48 hours
//! - `background`: one headless pass of everything above (iOS BG tasks, Android workers)
//! - `app`: [`Core`], all of the above wired once per process, plus event and deep-link routing
//! - `format`: Russian number/date/plural formatting shared with the UI; `time`: instants and local days
//! - `events`: the platform event bus and `Observable` values (session, photo progress)
//!
//! # Using it
//!
//! ```ignore
//! // Desktop: files, a fixture photo folder, the system browser for Keycloak.
//! let platform = hz_core::fake::platform(data_dir, hz_core::DEFAULT_SERVER);
//! // Phones: the JSON bridge; native events go to `native.deliver_event(json)`.
//! let native = hz_core::native::NativePlatform::new(channel);
//! let platform = native.platform(hz_core::DEFAULT_SERVER);
//!
//! let core = hz_core::Core::new(platform).await?;   // one per process
//! core.session.restore().await;                      // gate on core.session.subscribe()
//! core.sync(SyncReason::AppOpen).await;              // photos, drafts, Health, reminders, next BG run
//! let day = core.api.unary(pb::GetDayRequest::default(), |c, r| async move { c.diary().get_day(r).await }).await?;
//! let mut inbox = core.api.watch_drafts();           // DraftEvent stream; pass each draft to
//! core.photos.note_draft(&draft);                    //   so late photos join only open drafts
//! core.handle_event(ev).await;                       // every PlatformEvent of platform.events
//! // Headless (iOS hz_ios_bg_run, Android nativeBackgroundRun), deadline as Unix epoch ms:
//! hz_core::background::run_blocking(platform, "refresh", Deadline::from_epoch_ms(deadline_ms));
//! ```
//!
//! Every async method runs its network work on the core's tokio runtime ([`rt`]), so it can be awaited from
//! gpui's executor, from a native thread ([`rt::block_on`]) or from tokio. RPC failures are [`api::ApiError`]
//! (gRPC code, `hz-reason`, a Russian message); pass them to `Session::handle_error` so a lost session or a
//! closed account moves the login gate.

pub mod pb {
    #![allow(clippy::all, missing_docs)]
    tonic::include_proto!("hvatit.v1");
}

pub mod api;
pub mod app;
pub mod auth;
pub mod background;
/// The Keycloak login of a test account without a browser: e2e runs of debug builds only.
#[cfg(feature = "e2e-login")]
pub mod e2e_login;
pub mod events;
pub mod fake;
pub mod format;
pub mod health;
pub mod native;
pub mod photos;
pub mod platform;
pub mod reminders;
pub mod rt;
pub mod server;
pub mod storage;
pub mod time;

pub use app::{Core, CoreError, EventOutcome, Link, SyncReason};

#[cfg(test)]
mod testing;

/// The API protocol revision this app speaks (`AuthService.GetServerInfo.min_app_revision` above it means the
/// server no longer serves this app: the person must update). 2: ADR-0002 — `AuthMode`, `RedeemInvite`,
/// `SignOut`, the admin's invites and what a server says about itself.
pub const API_REVISION: i32 = 2;

/// The build's own server (ADR-0002 O2), `HZ_SERVER` at build time: the official app is built with its server and
/// opens on it, a debug build may name a local `foodbot api`. A build without `HZ_SERVER` (or with `HZ_SERVER=`)
/// has no server of its own and starts with the choice of one. Either way the person can choose another server on
/// the login screen. The Health sync ids of the build's own server have no host in them (`health`): a build of an
/// app already in people's hands keeps its `HZ_SERVER`.
pub const DEFAULT_SERVER: &str = match option_env!("HZ_SERVER") {
    Some(s) => s,
    None => "",
};

/// The OIDC redirect of the phone builds: the server's OIDC client must allow it.
pub const MOBILE_REDIRECT_URI: &str = "ru.siriusfrk.hvatit:/oauth2/callback";
/// The loopback redirect of the desktop build (RFC 8252 §7.3), port 33420 (ll uses 33419).
pub const DESKTOP_REDIRECT_URI: &str = "http://127.0.0.1:33420/callback";
pub const URL_SCHEME: &str = "ru.siriusfrk.hvatit";
