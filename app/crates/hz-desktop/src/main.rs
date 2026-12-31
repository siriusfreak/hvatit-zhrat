//! Desktop shell of «Хватит жрать»: a 390 × 844 window with the phone layout (iPhone insets and a simulated
//! status bar) around the desktop fakes of `hz_core::fake` (files, a folder of photos, the system browser for the
//! Keycloak login, Health and notifications in memory).
//!
//! ```text
//! hvatit [--server <url>] [--data <dir>] [--photos <dir>]   the app against a real server
//! hvatit --mock                            the design's mock data (no server)
//! hvatit --dark                            … in the dark theme
//! hvatit --locale en|ru                    the interface's language instead of the Mac's (= HZ_LOCALE)
//! hvatit --gallery <dir> [--dark] [--locale en] [--screens S13,S17] [--width 375,320] [--height 300] [--text 1.3]   PNGs of the screens (feature `e2e`)
//! hvatit --motion <dir> [--dark]                    a film strip of the motion pieces (feature `e2e`)
//! hvatit --e2e <dir>                       the scripted run on the mock (feature `e2e`); HZ_E2E=live: against
//!                                          --server, with --data and --photos
//! HZ_E2E=live-prod[-full] hvatit --e2e <dir> --server … --data … [--photos …]
//!                                          the production server with a test account (feature `e2e-login`:
//!                                          Keycloak's form answered with $HZ_E2E_USER / $HZ_E2E_PASS)
//! ```
//!
//! `--server` defaults to `$HZ_SERVER`, else `hz_core::DEFAULT_SERVER` (the `HZ_SERVER` of the build; none without
//! it: the app then starts with the choice of a server): it is the desktop's own server, as `HZ_SERVER` is a phone
//! build's. A server chosen in the app («Свой сервер» on the login screen) is remembered in `--data` and wins over
//! it; a data directory used with another server starts from
//! scratch (`hz_core::storage::KnownServer`). A local `foodbot api` is `http://127.0.0.1:9090` (h2c). `--data` defaults to `$HZ_DATA`, else `~/.local/share/hvatit`;
//! `--photos` is the folder that plays the phone's photo library (default `<data>/photos`, or `$HZ_PHOTOS`):
//! `food_*.jpg`, `receipt_*.jpg`, `scale_*.jpg`, or any image with a sidecar `<stem>.json` naming its kind and
//! capture time (`hz_core::fake::FolderPhotoLibrary`).

#[cfg(feature = "e2e")]
mod e2e;
#[cfg(feature = "e2e")]
mod e2e_account;
#[cfg(feature = "e2e")]
mod e2e_feedback;
#[cfg(feature = "e2e")]
mod e2e_food;
#[cfg(feature = "e2e")]
mod e2e_keyboard;
#[cfg(feature = "e2e")]
mod e2e_live;
#[cfg(feature = "e2e-login")]
mod e2e_prod;
#[cfg(feature = "e2e")]
mod e2e_server;
#[cfg(feature = "e2e")]
mod e2e_today;
#[cfg(feature = "e2e")]
mod e2e_water;
#[cfg(feature = "e2e")]
mod gallery;

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, Bounds, Size, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use hz_ui::{Insets, design};

/// Where the desktop keeps its state: `$HZ_DATA`, else `~/.local/share/hvatit`.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("HZ_DATA") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join(".local/share/hvatit")
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// What the real mode runs against.
#[derive(Clone, Debug)]
pub struct LiveArgs {
    pub server: String,
    pub data: PathBuf,
    pub photos: Option<PathBuf>,
}

impl LiveArgs {
    pub fn from(args: &[String]) -> Self {
        let server = value(args, "--server")
            .or_else(|| {
                std::env::var("HZ_SERVER")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| hz_core::DEFAULT_SERVER.to_string());
        let data = value(args, "--data")
            .map(PathBuf::from)
            .unwrap_or_else(data_dir);
        let photos = value(args, "--photos").map(PathBuf::from);
        Self {
            server,
            data,
            photos,
        }
    }

    /// The desktop's platform: `hz_core::fake` under `data`, the photo library from `photos` when given.
    pub fn parts(&self) -> hz_core::fake::FakeParts {
        let mut parts = hz_core::fake::parts(self.data.clone(), self.server.clone());
        if let Some(dir) = &self.photos {
            let library = Arc::new(hz_core::fake::FolderPhotoLibrary::new(
                dir.clone(),
                self.data.join("cache"),
            ));
            parts.photos = library.clone();
            parts.platform.photos = library;
        }
        // e2e builds: a test account signs in without a browser, Keycloak's form answered with its credentials.
        #[cfg(feature = "e2e-login")]
        if hz_core::e2e_login::FormLoginBrowser::credentials_present() {
            log::info!(
                "hvatit: the Keycloak login form is answered for ${} (e2e-login)",
                hz_core::e2e_login::USER_VAR
            );
            parts.platform.auth = Arc::new(hz_core::e2e_login::FormLoginBrowser::new(
                hz_core::DESKTOP_REDIRECT_URI,
            ));
        }
        parts
    }
}

/// The simulated status bar shows the time of day (refreshed every minute).
fn status_time() -> String {
    let z = jiff::ZonedDateTime::now();
    format!("{}:{:02}", z.hour(), z.minute())
}

fn main() {
    // stderr, and the app's recent log of «Сообщить о проблеме» (hz_core::diag, ADR-0006 §3.2).
    let logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).build();
    let max = logger.filter().max(log::LevelFilter::Info);
    if log::set_boxed_logger(Box::new(hz_core::diag::Tee(logger))).is_ok() {
        log::set_max_level(max);
    }
    let args: Vec<String> = std::env::args().collect();
    let dark = flag(&args, "--dark");
    // The interface's language (ADR-0003): `--locale` wins over the Mac's languages, for this process and for the
    // core it builds (`hz_core::fake::desktop_languages` reads HZ_LOCALE).
    if let Some(l) = value(&args, "--locale") {
        // SAFETY: still single-threaded here (no runtime, no window, the logger spawns nothing).
        unsafe { std::env::set_var("HZ_LOCALE", l) };
    } else if value(&args, "--e2e").is_some() && std::env::var_os("HZ_LOCALE").is_none() {
        // The e2e scenarios check the Russian texts (the reference): an English Mac must not fail them.
        // SAFETY: as above.
        unsafe { std::env::set_var("HZ_LOCALE", "ru") };
    }
    hz_core::i18n::set_current(hz_core::i18n::Locale::from_languages(
        &hz_core::fake::desktop_languages(),
    ));

    #[cfg(feature = "e2e")]
    if let Some(dir) = value(&args, "--motion") {
        std::process::exit(gallery::film(PathBuf::from(dir), dark));
    }
    if let Some(dir) = value(&args, "--gallery") {
        #[cfg(feature = "e2e")]
        {
            let screens = value(&args, "--screens");
            std::process::exit(gallery::run(
                PathBuf::from(dir),
                dark,
                hz_core::i18n::current(),
                screens.as_deref(),
                &gallery::widths(value(&args, "--width").as_deref()),
                value(&args, "--height").and_then(|v| v.parse().ok()),
                value(&args, "--text").and_then(|v| v.parse().ok()),
            ));
        }
        #[cfg(not(feature = "e2e"))]
        {
            eprintln!(
                "--gallery {dir}: this build has no `e2e` feature (cargo run -p hz-desktop --features e2e -- --gallery <dir>)"
            );
            std::process::exit(2);
        }
    }
    if let Some(dir) = value(&args, "--e2e") {
        #[cfg(feature = "e2e")]
        std::process::exit(e2e::run(PathBuf::from(dir), LiveArgs::from(&args)));
        #[cfg(not(feature = "e2e"))]
        {
            eprintln!(
                "--e2e {dir}: this build has no `e2e` feature (cargo run -p hz-desktop --features e2e -- --e2e <dir>)"
            );
            std::process::exit(2);
        }
    }

    let mock = flag(&args, "--mock");
    let live = LiveArgs::from(&args);
    let platform = if mock {
        hz_core::fake::platform(live.data.join("mock"), hz_core::DEFAULT_SERVER)
    } else {
        log::info!(
            "hvatit: server {}, data {}, photos {}",
            live.server,
            live.data.display(),
            live.photos
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<data>/photos".into())
        );
        live.parts().platform
    };
    gpui::Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(hz_ui::Assets)
        .run(move |cx: &mut App| {
            hz_ui::init(platform, cx);
            hz_ui::i18n::follow_system(hz_core::i18n::current(), cx);
            hz_ui::platform::set_insets(Insets::IPHONE, cx);
            cx.set_global(hz_ui::platform::SimulatedChrome {
                time: if mock { "13:40".into() } else { status_time() },
            });
            if !mock {
                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_secs(20))
                            .await;
                        cx.update(|cx| {
                            cx.set_global(hz_ui::platform::SimulatedChrome {
                                time: status_time(),
                            });
                            cx.refresh_windows();
                        });
                    }
                })
                .detach();
            }
            if dark {
                design::set_theme(design::ThemeChoice::Dark, cx);
            }
            let bounds = Bounds::centered(None, size(px(390.), px(844.)), cx);
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(Size {
                    width: px(320.),
                    height: px(560.),
                }),
                titlebar: Some(TitlebarOptions {
                    title: Some(hz_ui::i18n::app_name().into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let opened = if mock {
                cx.open_window(opts, hz_ui::build_mock_root)
            } else {
                cx.open_window(opts, hz_ui::build_root)
            };
            opened.expect("open window");
            cx.activate(true);
        });
}
