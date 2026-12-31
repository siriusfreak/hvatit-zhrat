//! The live app against the production server with a test account (feature `e2e-login`): `HZ_E2E=live-prod[-full]
//! hvatit --e2e <dir> --server https://hvatit.siriusfrk.me --data <fresh dir> --photos <dir>`. Keycloak's own
//! login page is answered with `HZ_E2E_USER` / `HZ_E2E_PASS` by `hz_core::e2e_login` (no browser, no person);
//! everything after it is the app as it ships: the live stores, the core with the desktop fakes, real taps.
//!
//! - `live-prod`: a smoke that leaves the account as it was. The onboarding of the fresh device is skipped step by
//!   step (no photos, no Health, no notifications, the profile untouched); «Сегодня», «Нашлось» from `WatchDrafts`,
//!   «Графики», «Банк», Settings, «Выйти».
//! - `live-prod-full`: the whole loop with the real AI, ending with the account deleted (a test account: a new empty
//!   one is made at its next login). The `--photos` folder is filled from `$HZ_E2E_FOOD` (`borscht/img`,
//!   `pelmeni/img`, `syrniki/img`): borscht and pelmeni 20 minutes apart (one meal), syrniki 3 hours later, with
//!   EXIF capture times and file times to match. S01 → the onboarding as it comes (S03 consent on, S04 «с чистого
//!   листа», S05 photo access, S08 Health, S09 notifications, S10–S12 the norm when the account has none) → the
//!   loop scans, groups into two drafts, uploads, the AI fills them → «Записать» with «Отменить», then for good
//!   → the other corrected on S16 («это была половина порции») and confirmed → «Сегодня», «История» and its day,
//!   «Графики», «Банк» show the meals → water +250, +330 and «Убрать последний» → S21 «Удалить приём» with
//!   «Вернуть» → a meal in words rejected with «Не еда» and «Вернуть», then removed for good → Settings → S34
//!   «Удалить аккаунт» with its hold → signed in again: a new, empty account.
//!
//! The test account may be in use by other e2e runs at the same time (the phones'): this run tells its own drafts
//! by the groups its device submitted and its meals by their ids, never «Записать все», and checks the day as the
//! server has it, whoever else wrote to it. The deletion waits until nothing of the others changed for
//! `$HZ_E2E_QUIET_S` (300 s) and every run that wrote a status line «- HH:MM iOS …» / «- HH:MM Android …» into
//! `$HZ_E2E_SHARED_NOTE` has written its «- HH:MM <name>: done» (at most `$HZ_E2E_QUIET_MAX_S`, 4 500 s; past it
//! the account is left as it is and the check says why). This run's own status lines go into that note too.
//!
//! A PNG of every step (light; «Нашлось» and «Сегодня» also dark) and `<dir>/report.json` with the checks, what the
//! AI made of the photos and the server's numbers.

use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

use gpui::{App, AsyncApp};
use hz_core::{
    pb,
    platform::{NotifyAccess, PhotoAccess},
    time::now_ms,
};
use hz_ui::{
    Env, design, marks,
    model::draft::{Draft, Status},
    shell::routes::{Route, Tab, TargetsStep},
    stores::Gate,
};
use jiff::{Timestamp, tz::TimeZone};
use serde_json::json;

use crate::{
    LiveArgs,
    e2e::Run,
    e2e_live::{back_to_tabs, open, route, toast},
};

/// What the AI is told about the syrniki on S16.
const CORRECTION: &str = "это была половина порции";
/// The meal in words that is rejected.
const WORDS: &str = "кусок торта";

pub fn run(dir: PathBuf, live: LiveArgs, full: bool) -> i32 {
    let _ = fs::create_dir_all(&dir);
    if !hz_core::e2e_login::FormLoginBrowser::credentials_present() {
        // A server without login (a local dry run) needs none; production refuses the login without them.
        println!(
            "e2e prod: {} / {} are not set: only a server without login lets this run in",
            hz_core::e2e_login::USER_VAR,
            hz_core::e2e_login::PASS_VAR
        );
    }
    // The board's light theme for the screenshots (the setting the app applies once its core is up).
    if let Ok(store) = hz_core::storage::Store::open(&live.data) {
        let _ = store
            .update::<hz_core::storage::Settings, _>(|s| s.theme = hz_core::storage::Theme::Light);
    }
    let library = if full {
        let Some(lib) = live.photos.clone() else {
            eprintln!("e2e prod: the full run needs --photos <dir> (its photo library)");
            return 2;
        };
        let Some(food) = std::env::var_os("HZ_E2E_FOOD").map(PathBuf::from) else {
            eprintln!(
                "e2e prod: HZ_E2E_FOOD names the folder of borscht/, pelmeni/, syrniki/ photos"
            );
            return 2;
        };
        match prepare_library(&food, &lib, now_ms()) {
            Ok(plan) => Some(plan),
            Err(e) => {
                eprintln!("e2e prod: the photo library: {e}");
                return 2;
            }
        }
    } else {
        None
    };
    let parts = live.parts();
    // A phone that has not been asked yet: the onboarding's prompts are answered by the fakes.
    parts.photos.set_access(PhotoAccess::NotDetermined);
    parts.notifier.set_access(NotifyAccess::NotDetermined);
    let health = parts.health.clone();
    let platform = parts.platform.clone();
    let data = live.data.clone();
    println!(
        "e2e prod: server {}, data {}, photos {:?}",
        live.server,
        live.data.display(),
        live.photos
    );
    gpui::Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(hz_ui::Assets)
        .run(move |cx: &mut App| {
            hz_ui::init(platform, cx);
            design::set_reduce_motion(true, cx);
            let z = jiff::ZonedDateTime::now();
            cx.set_global(hz_ui::platform::SimulatedChrome {
                time: format!("{}:{:02}", z.hour(), z.minute()),
            });
            let (handle, env) = open(cx);
            let run = Run::new(handle, env, dir);
            cx.spawn(async move |cx| {
                let ok = match library {
                    Some(plan) => whole(run, plan, health, data, cx).await,
                    None => smoke(run, cx).await,
                };
                std::process::exit(if ok { 0 } else { 1 });
            })
            .detach();
        });
    1
}

// ---------------------------------------------------------------------------------------------------------------
// The photo library
// ---------------------------------------------------------------------------------------------------------------

/// One photo of the library: its source dish, its file, when it was "taken".
#[derive(Clone, Debug)]
pub struct Planned {
    pub dish: &'static str,
    pub file: String,
    pub taken_ms: i64,
}

/// Fills `lib` with the three plates of the run (any image or sidecar of an earlier run goes first): borscht and
/// pelmeni 20 minutes apart, syrniki 3 hours after the pelmeni and 25 minutes ago, so every group is settled when
/// the app scans. Capture time = EXIF DateTimeOriginal + OffsetTimeOriginal (local time), arrival = the file time.
fn prepare_library(food: &Path, lib: &Path, now: i64) -> io::Result<Vec<Planned>> {
    let syrniki = now - 25 * 60_000;
    let pelmeni = syrniki - 3 * 3_600_000;
    let borscht = pelmeni - 20 * 60_000;
    let tz = TimeZone::system();
    let midnight = Timestamp::from_millisecond(now)
        .map_err(io::Error::other)?
        .to_zoned_datetime(tz.clone())
        .start_of_day()
        .map_err(io::Error::other)?
        .timestamp()
        .as_millisecond();
    if borscht < midnight + 5 * 60_000 {
        return Err(io::Error::other(
            "too early in the day: the first plate would be yesterday's (run after 04:20)",
        ));
    }
    fs::create_dir_all(lib)?;
    for entry in fs::read_dir(lib)? {
        let p = entry?.path();
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if p.is_file() && matches!(ext.as_deref(), Some("jpg" | "jpeg" | "png" | "json")) {
            fs::remove_file(&p)?;
        }
    }
    let mut plan = Vec::new();
    for (dish, taken_ms) in [
        ("borscht", borscht),
        ("pelmeni", pelmeni),
        ("syrniki", syrniki),
    ] {
        let src = [
            food.join(dish).join("img"),
            food.join(format!("{dish}.jpg")),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::other(format!("no photo of {dish} in {}", food.display())))?;
        let at = Timestamp::from_millisecond(taken_ms)
            .map_err(io::Error::other)?
            .to_zoned_datetime(tz.clone());
        let local = at.strftime("%Y:%m:%d %H:%M:%S").to_string();
        let offset = at.strftime("%:z").to_string();
        let jpeg = with_exif(&unique(&fs::read(&src)?, taken_ms)?, &local, &offset)?;
        let file = format!("food_{dish}.jpg");
        let path = lib.join(&file);
        fs::File::create(&path)?.write_all(&jpeg)?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(UNIX_EPOCH + Duration::from_millis(taken_ms as u64))?;
        // The library reads it back as the phone would: the EXIF time, in this zone.
        let read = hz_core::fake::exif_taken_ms(&path, &tz);
        if read != Some(taken_ms / 1000 * 1000) {
            return Err(io::Error::other(format!(
                "{file}: EXIF says {read:?}, planned {taken_ms}"
            )));
        }
        plan.push(Planned {
            dish,
            file,
            taken_ms: taken_ms / 1000 * 1000,
        });
    }
    Ok(plan)
}

/// The photo with a 2 × 2 corner of its own (a colour from `seed`), re-encoded: every run's photos are other
/// photos, as two shots of a plate are. (The server keeps one object for the same bytes; a later run on the same
/// account would otherwise send the earlier run's photos again.)
fn unique(jpeg: &[u8], seed: i64) -> io::Result<Vec<u8>> {
    let mut img = image::load_from_memory(jpeg)
        .map_err(io::Error::other)?
        .to_rgb8();
    let c = seed.to_le_bytes();
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        if x < img.width() && y < img.height() {
            img.put_pixel(x, y, image::Rgb([c[0], c[1], c[2]]));
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)
        .encode_image(&img)
        .map_err(io::Error::other)?;
    Ok(out)
}

/// `jpeg` with an EXIF APP1 segment right after SOI carrying DateTimeOriginal (`2026:12:26 07:05:00`) and
/// OffsetTimeOriginal (`+01:00`); an EXIF segment it had is dropped, every other segment and the image stay.
pub fn with_exif(jpeg: &[u8], local: &str, offset: &str) -> io::Result<Vec<u8>> {
    if jpeg.len() < 4 || jpeg[..2] != [0xFF, 0xD8] {
        return Err(io::Error::other("not a JPEG"));
    }
    // TIFF, little endian: IFD0 with one entry (ExifIFDPointer) → the Exif IFD with the two ASCII tags.
    let entries: [(u16, Vec<u8>); 2] = [
        (0x9003, format!("{local}\0").into_bytes()),
        (0x9011, format!("{offset}\0").into_bytes()),
    ];
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    let exif_ifd: u32 = 8 + 2 + 12 + 4;
    tiff.extend_from_slice(&0x8769u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&exif_ifd.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    let data_at = exif_ifd + 2 + 12 * entries.len() as u32 + 4;
    tiff.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut data = Vec::new();
    for (tag, value) in &entries {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(value.len() as u32).to_le_bytes());
        if value.len() <= 4 {
            let mut v = value.clone();
            v.resize(4, 0);
            tiff.extend_from_slice(&v);
        } else {
            tiff.extend_from_slice(&(data_at + data.len() as u32).to_le_bytes());
            data.extend_from_slice(value);
        }
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&data);
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend_from_slice(&tiff);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&app1);
    // The segments before the image data, without an old EXIF; from SOS on, everything as it was.
    let mut i = 2;
    while i + 4 <= jpeg.len() && jpeg[i] == 0xFF && jpeg[i + 1] != 0xDA {
        if jpeg[i + 1] == 0xFF {
            i += 1;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
        let end = (i + 2 + len).min(jpeg.len());
        let seg = &jpeg[i..end];
        let old_exif = jpeg[i + 1] == 0xE1 && seg.get(4..10) == Some(b"Exif\0\0".as_slice());
        if !old_exif {
            out.extend_from_slice(seg);
        }
        i = end;
    }
    out.extend_from_slice(&jpeg[i..]);
    Ok(out)
}

// ---------------------------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------------------------

/// A shot of the screen in the dark theme too (the board has both), then back to light.
async fn shot_dark(r: &mut Run, name: &str, cx: &mut AsyncApp) {
    cx.update(|cx| design::set_theme(design::ThemeChoice::Dark, cx));
    r.settle(3, cx).await;
    r.shot(&format!("{name}-dark"), cx);
    cx.update(|cx| design::set_theme(design::ThemeChoice::Light, cx));
    r.settle(2, cx).await;
}

/// The AI has answered: a proposal (or its question), or its verdict.
fn answered(d: &Draft) -> bool {
    matches!(
        d.status,
        Status::Ready | Status::NeedsAnswer | Status::NotFood { .. } | Status::Failed
    )
}

/// What the AI made of a draft, for the report.
fn described(d: &Draft) -> serde_json::Value {
    json!({
        "id": d.id,
        "version": d.version,
        "status": format!("{:?}", d.status),
        "photos": d.photo_count,
        "meal": format!("{:?}", d.meal),
        "time": format!("{}–{}", d.from.list(), d.to.list()),
        "title": d.proposal.as_ref().map(|p| p.title.clone()).or_else(|| d.headline.clone()),
        "kcal": d.proposal.as_ref().map(|p| p.kcal),
        "confidence": d.proposal.as_ref().map(|p| format!("{:?}", p.confidence)),
        "items": d.proposal.as_ref().map(|p| p
            .items
            .iter()
            .map(|i| format!("{} · {} · {}", i.name, i.amount_text(), i.kcal))
            .collect::<Vec<_>>()),
        "question": d.question.as_ref().map(|q| json!({"text": q.text, "options": q.options, "default": q.default_option})),
        "refinements": d.refinements,
    })
}

fn find(env: &Env, cx: &App, id: i64) -> Option<Draft> {
    env.stores
        .inbox
        .read(cx)
        .drafts
        .iter()
        .find(|d| d.id == id)
        .cloned()
}

fn visible_ids(env: &Env, cx: &App) -> Vec<i64> {
    env.stores
        .inbox
        .read(cx)
        .visible()
        .iter()
        .map(|d| d.id)
        .collect()
}

/// `GetDraft` of `id` straight from the server: (status, version, meal ids).
async fn server_draft(id: i64, cx: &mut AsyncApp) -> Option<(pb::DraftStatus, i32, Vec<i64>)> {
    let core = cx.update(|cx| hz_ui::live::core(cx).cloned())?;
    let r = core
        .api
        .unary(pb::GetDraftRequest { draft_id: id }, |c, r| async move {
            c.capture().get_draft(r).await
        })
        .await
        .ok()?;
    let d = r.draft?;
    Some((
        pb::DraftStatus::try_from(d.status).unwrap_or(pb::DraftStatus::Unspecified),
        d.version,
        d.meal_ids,
    ))
}

/// The onboarding as it comes on a fresh device, answered as a person who wants the whole app would: consent,
/// a fresh start, photo access, Health, notifications, and the norm when the account has none.
async fn onboarding(r: &mut Run, cx: &mut AsyncApp) {
    for _ in 0..16 {
        r.settle(3, cx).await;
        let now = r.read(cx, route);
        println!("e2e prod: onboarding at {now:?}");
        match now {
            Route::Consent => {
                r.shot("consent", cx);
                r.click("consent-agree", cx).await;
                r.wait("SetConsent(true)", 20, cx, |env, cx| {
                    env.stores.account.read(cx).me.ai_consent && route(env, cx) != Route::Consent
                })
                .await;
            }
            Route::Telegram { .. } => {
                r.shot("telegram", cx);
                r.click("telegram-fresh", cx).await;
            }
            Route::PhotosAuto => {
                r.shot("photos-primer", cx);
                r.click("photos-allow", cx).await;
                r.wait("the photo access answered", 10, cx, |env, cx| {
                    route(env, cx) != Route::PhotosAuto
                })
                .await;
            }
            Route::Health => {
                r.shot("health", cx);
                r.click("health-connect", cx).await;
            }
            Route::NotificationsPrimer => {
                r.shot("notifications-primer", cx);
                r.click("notifications-allow", cx).await;
            }
            Route::Targets(TargetsStep::About) => {
                r.click("targets-sex-0", cx).await;
                for (mark, value) in [
                    ("targets-age", "41"),
                    ("targets-height", "180"),
                    ("targets-weight", "84"),
                ] {
                    r.click_at(mark, 0.5, 0.78, cx).await;
                    r.type_text(value, cx).await;
                }
                r.settle(2, cx).await;
                r.shot("targets-about", cx);
                r.click("targets-next", cx).await;
            }
            Route::Targets(TargetsStep::Activity) => {
                r.click("targets-goal-1", cx).await;
                r.settle(2, cx).await;
                r.shot("targets-activity", cx);
                r.click("targets-count", cx).await;
                r.wait("the server's preview of the norm", 20, cx, |env, cx| {
                    env.stores.account.read(cx).wizard.preview.is_some()
                })
                .await;
            }
            Route::Targets(TargetsStep::Result) => {
                r.settle(2, cx).await;
                let kcal = r.read(cx, |env, cx| {
                    env.stores
                        .account
                        .read(cx)
                        .wizard
                        .preview
                        .map(|d| d.kcal)
                        .unwrap_or(0)
                });
                // 41 years, 180 cm, 84 kg, «лёгкий», −15 % (the local run's 2 100 with the same server code).
                r.check(
                    "PreviewTargets from production: 2 100 ккал for 41 · 180 · 84, «лёгкий», −15 %",
                    kcal == 2100,
                    format!("{kcal}"),
                );
                r.shot("targets-result", cx);
                r.click("targets-save", cx).await;
                r.wait("the norm saved", 20, cx, |env, cx| {
                    !matches!(route(env, cx), Route::Targets(_))
                })
                .await;
            }
            Route::Today | Route::Inbox | Route::History | Route::Charts | Route::Bank => {
                let active = r.read(cx, |env, cx| env.stores.account.read(cx).onboarding.active);
                if !active {
                    return;
                }
            }
            other => {
                r.check(
                    "the onboarding goes on",
                    false,
                    format!("stuck at {other:?}: {}", marks::names().join(",")),
                );
                return;
            }
        }
    }
    r.check(
        "the onboarding ends",
        false,
        format!("{:?}", r.read(cx, route)),
    );
}

/// Waits until no toast is on screen (at most `secs`): a toast covers the bottom of the list.
async fn no_toast(r: &mut Run, secs: u64, cx: &mut AsyncApp) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs)
        && r.read(cx, |env, cx| env.stores.toasts.read(cx).current().is_some())
    {
        r.pause(200, cx).await;
    }
}

/// The tabs (back from anything pushed), then `tab`.
async fn go_tab(r: &mut Run, tab: &str, cx: &mut AsyncApp) -> bool {
    back_to_tabs(r, cx).await;
    let ok = r.click(&format!("tab-{tab}"), cx).await;
    r.settle(2, cx).await;
    ok
}

// ---------------------------------------------------------------------------------------------------------------
// The whole loop
// ---------------------------------------------------------------------------------------------------------------

/// Today on the server (`GetDay`): the meals (id, kcal), what was eaten, the target with the bank, the water.
#[derive(Clone, Debug, Default, PartialEq)]
struct ServerDay {
    meals: Vec<(i64, i64)>,
    kcal: i64,
    target: i64,
    water: i64,
}

impl ServerDay {
    fn kcal_of(&self, meal: i64) -> Option<i64> {
        self.meals.iter().find(|m| m.0 == meal).map(|m| m.1)
    }
}

async fn server_today(cx: &mut AsyncApp) -> Option<ServerDay> {
    let core = cx.update(|cx| hz_ui::live::core(cx).cloned())?;
    let r = core
        .api
        .unary(pb::GetDayRequest { date: None }, |c, r| async move {
            c.diary().get_day(r).await
        })
        .await
        .ok()?;
    let d = r.day?;
    Some(ServerDay {
        meals: d
            .meals
            .iter()
            .map(|m| (m.id, m.totals.map(|t| t.kcal.round() as i64).unwrap_or(0)))
            .collect(),
        kcal: d.totals.map(|t| t.kcal.round() as i64).unwrap_or(0),
        target: d.targets.map(|t| t.effective_kcal as i64).unwrap_or(0),
        water: i64::from(d.water_ml),
    })
}

/// The groups this device submitted (`group_drafts` in its data directory): asset ids → draft id. The review
/// account is shared with the phones' e2e runs: this run tells its own drafts by them.
fn my_groups(data: &Path) -> Vec<(Vec<String>, i64)> {
    let Ok(store) = hz_core::storage::Store::open(data) else {
        return vec![];
    };
    store
        .load::<hz_core::storage::GroupDrafts>()
        .groups
        .values()
        .filter(|g| g.draft_id > 0)
        .map(|g| (g.asset_ids.clone(), g.draft_id))
        .collect()
}

/// What other devices did on the account (their drafts and the day's meals and water that are not this run's):
/// the quiet wait before the deletion compares it.
async fn others(mine: &[i64], my_meals: &[i64], r: &Run, cx: &mut AsyncApp) -> String {
    let drafts = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .drafts
            .iter()
            .filter(|d| d.id > 0 && !mine.contains(&d.id))
            .map(|d| format!("{}:{}:{:?}", d.id, d.version, d.status))
            .collect::<Vec<_>>()
    });
    let day = server_today(cx).await.unwrap_or_default();
    let meals: Vec<String> = day
        .meals
        .iter()
        .filter(|m| !my_meals.contains(&m.0))
        .map(|m| format!("{}:{}", m.0, m.1))
        .collect();
    format!(
        "drafts [{}] meals [{}] water {}",
        drafts.join(" "),
        meals.join(" "),
        day.water
    )
}

/// The note the parallel e2e runs of the shared account keep (`$HZ_E2E_SHARED_NOTE`, Markdown status lines «- 10:58
/// iOS (…): …»): the runs that wrote a status line there, and whether one of their lines says «done».
fn shared_note() -> Option<(PathBuf, Vec<(String, bool)>)> {
    let path = PathBuf::from(std::env::var_os("HZ_E2E_SHARED_NOTE")?);
    let text = fs::read_to_string(&path).ok()?;
    let runs = ["iOS", "Android"]
        .iter()
        .filter_map(|name| {
            let lines: Vec<String> = text.lines().filter_map(|l| status_of(l, name)).collect();
            (!lines.is_empty()).then(|| (name.to_string(), lines.iter().any(|l| says_done(l))))
        })
        .collect();
    Some((path, runs))
}

/// What a status line of `name` says («- 10:58 iOS (simulator): running…» → « (simulator): running…»).
fn status_of(line: &str, name: &str) -> Option<String> {
    let rest = line.strip_prefix("- ")?;
    let time = rest.get(..5)?;
    let b = time.as_bytes();
    let clock = b[2] == b':' && [0, 1, 3, 4].iter().all(|i| b[*i].is_ascii_digit());
    if !clock {
        return None;
    }
    rest.get(5..)?
        .strip_prefix(' ')?
        .strip_prefix(name)
        .map(str::to_string)
}

/// The status says the run is done with the account: «: done» right after the name (and its «(…)»), as in «- 11:40
/// iOS: done» or «- 11:40 iOS (simulator): done, the account is free». A «done» further on is about something else
/// («iOS: first run done; a final run starts now»), and asking for another's «iOS: done» line is not being done.
fn says_done(status: &str) -> bool {
    let mut rest = status.trim_start();
    if let Some(r) = rest.strip_prefix('(') {
        let Some(close) = r.find(')') else {
            return false;
        };
        rest = r[close + 1..].trim_start();
    }
    let Some(said) = rest.strip_prefix(':') else {
        return false;
    };
    let said = said.trim_start().to_lowercase();
    said.strip_prefix("done")
        .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric()))
}

/// A status line of this run in the shared note.
fn tell(line: &str) {
    let Some(path) = std::env::var_os("HZ_E2E_SHARED_NOTE") else {
        return;
    };
    let z = jiff::ZonedDateTime::now();
    if let Ok(mut f) = fs::OpenOptions::new().append(true).open(path) {
        let _ = writeln!(f, "- {:02}:{:02} desktop: {line}", z.hour(), z.minute());
    }
}

/// The phones' e2e runs use the same account: the deletion waits until nothing of theirs changed for `quiet` and
/// every run that announced itself in the shared note says it is done (at most `max`), so it does not pull the
/// account from under a run in progress. Returns whether the deletion may go, and what was seen.
async fn wait_quiet(
    r: &mut Run,
    mine: &[i64],
    my_meals: &[i64],
    cx: &mut AsyncApp,
) -> (bool, serde_json::Value) {
    let secs = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(d)
    };
    let quiet = Duration::from_secs(secs("HZ_E2E_QUIET_S", 300));
    let max = Duration::from_secs(secs("HZ_E2E_QUIET_MAX_S", 4500));
    let start = Instant::now();
    let mut last = others(mine, my_meals, r, cx).await;
    let mut since = Instant::now();
    let mut changes = vec![last.clone()];
    let runs_done = || shared_note().is_none_or(|(_, runs)| runs.iter().all(|(_, done)| *done));
    println!(
        "e2e prod: waiting for the account to be quiet ({} s) and the other runs to be done: {last} {:?}",
        quiet.as_secs(),
        shared_note().map(|n| n.1)
    );
    tell(&format!(
        "my steps are done; «Удалить аккаунт» waits until the account is quiet for {} min and every run here says done",
        quiet.as_secs() / 60
    ));
    while (since.elapsed() < quiet || !runs_done()) && start.elapsed() < max {
        r.pause(10_000, cx).await;
        let now = others(mine, my_meals, r, cx).await;
        if now != last {
            println!(
                "e2e prod: +{:>4}s another device: {now}",
                start.elapsed().as_secs()
            );
            changes.push(now.clone());
            last = now;
            since = Instant::now();
        }
    }
    let go = since.elapsed() >= quiet && runs_done();
    (
        go,
        json!({
            "waited_s": start.elapsed().as_secs(),
            "quiet": since.elapsed() >= quiet,
            "runs": shared_note().map(|n| n.1),
            "other_devices": changes,
        }),
    )
}

async fn whole(
    mut r: Run,
    plan: Vec<Planned>,
    health: std::sync::Arc<hz_core::fake::MemoryHealthStore>,
    data: PathBuf,
    cx: &mut AsyncApp,
) -> bool {
    r.note(
        "the photo library",
        json!(
            plan.iter()
                .map(|p| json!({
                    "file": p.file,
                    "dish": p.dish,
                    "taken": Timestamp::from_millisecond(p.taken_ms)
                        .map(|t| t.to_zoned_datetime(TimeZone::system()).strftime("%H:%M").to_string())
                        .unwrap_or_default(),
                }))
                .collect::<Vec<_>>()
        ),
    );
    let started = Instant::now();
    tell("full run started");
    // ---- S01 on a fresh device, then the login through Keycloak's form (a server without login, the local dry
    // run, lets the device in at once).
    let restored = r
        .wait("the session restored", 30, cx, |env, cx| {
            env.stores.session.read(cx).gate != Gate::Restoring
        })
        .await;
    r.settle(3, cx).await;
    let no_login = r.read(cx, |env, cx| {
        env.stores.session.read(cx).gate != Gate::SignedOut
    });
    if no_login {
        println!("e2e prod: a server without login: the device is in without S01");
    } else {
        r.shot("login", cx);
    }
    if !restored || (!no_login && !r.click("login", cx).await) {
        r.report();
        return false;
    }
    let inside = r
        .wait("signed in through Keycloak", 60, cx, |env, cx| {
            matches!(
                env.stores.session.read(cx).gate,
                Gate::Ready | Gate::Consent | Gate::Pending | Gate::Blocked
            )
        })
        .await;
    let (gate, name, error) = r.read(cx, |env, cx| {
        let s = env.stores.session.read(cx);
        (s.gate, s.name.clone(), s.error.clone())
    });
    r.check(
        "the review account is in (approved by its realm role)",
        inside && matches!(gate, Gate::Ready | Gate::Consent),
        format!("{gate:?} «{name}» {error:?}"),
    );
    if !inside || !matches!(gate, Gate::Ready | Gate::Consent) {
        r.shot("login-failed", cx);
        r.report();
        return false;
    }
    let me = cx.update(|cx| hz_ui::live::core(cx).and_then(|c| c.session.state().me().cloned()));
    let user_id = me.as_ref().map(|m| m.user_id).unwrap_or(0);
    let before = server_today(cx).await.unwrap_or_default();
    r.note(
        "the account at the start",
        json!({
            "user_id": user_id,
            "consent": me.as_ref().map(|m| m.ai_consent),
            "gate": format!("{gate:?}"),
            "today_meals": before.meals.len(),
            "today_kcal": before.kcal,
            "today_water_ml": before.water,
        }),
    );

    // ---- The onboarding of this device.
    onboarding(&mut r, cx).await;
    let (consent, targets) = r.read(cx, |env, cx| {
        let a = env.stores.account.read(cx);
        (a.me.ai_consent, a.me.targets_set)
    });
    r.check(
        "after the onboarding: AI consent on, a norm",
        consent && targets,
        format!("consent {consent}, targets {targets}"),
    );
    r.settle(3, cx).await;
    r.shot("today-start", cx);

    // ---- The automatic loop: scan → groups → uploads → SubmitPhotoGroup → the AI → «Нашлось».
    go_tab(&mut r, "inbox", cx).await;
    r.settle(2, cx).await;
    r.shot("inbox-loop", cx);
    let t0 = Instant::now();
    let mut seen_states = Vec::new();
    let mut groups = vec![];
    let mut ready = false;
    let mut shot_waiting = false;
    while t0.elapsed() < Duration::from_secs(420) {
        groups = my_groups(&data);
        let ids: Vec<i64> = groups.iter().map(|g| g.1).collect();
        let now = r.read(cx, |env, cx| {
            env.stores
                .inbox
                .read(cx)
                .drafts
                .iter()
                .filter(|d| d.id < 0 || ids.contains(&d.id))
                .map(|d| format!("{}:{:?}", d.id, d.status))
                .collect::<Vec<_>>()
                .join(" ")
        });
        if seen_states.last() != Some(&now) {
            println!("e2e prod: +{:>3}s my cards {now}", t0.elapsed().as_secs());
            seen_states.push(now);
            if !shot_waiting && ids.len() == 2 {
                // The drafts are on the server, the AI looks at them.
                r.settle(2, cx).await;
                r.shot("inbox-ai-working", cx);
                shot_waiting = true;
            }
        }
        let done = ids.len() == 2
            && r.read(cx, |env, cx| {
                ids.iter()
                    .all(|id| find(env, cx, *id).is_some_and(|d| answered(&d)))
            });
        if done {
            ready = true;
            break;
        }
        r.pause(500, cx).await;
    }
    let file = |dish: &str| format!("food_{dish}.jpg");
    let group_of = |files: &[String]| {
        groups
            .iter()
            .find(|g| {
                let mut a = g.0.clone();
                a.sort();
                let mut b = files.to_vec();
                b.sort();
                a == b
            })
            .map(|g| g.1)
    };
    let pair_id = group_of(&[file("borscht"), file("pelmeni")]);
    let single_id = group_of(&[file("syrniki")]);
    let mine: Vec<i64> = groups.iter().map(|g| g.1).collect();
    let pair = pair_id.and_then(|id| r.read(cx, |env, cx| find(env, cx, id)));
    let single = single_id.and_then(|id| r.read(cx, |env, cx| find(env, cx, id)));
    r.note(
        "the loop",
        json!({
            "seconds": t0.elapsed().as_secs(),
            "my_cards": seen_states,
            "groups": groups.iter().map(|g| json!({"photos": g.0, "draft": g.1})).collect::<Vec<_>>(),
            "pair": pair.as_ref().map(described),
            "single": single.as_ref().map(described),
        }),
    );
    r.check(
        "the loop: 3 photos → 2 groups (borscht + pelmeni, syrniki) → 2 drafts the AI answered",
        ready && groups.len() == 2 && pair.is_some() && single.is_some(),
        format!("{groups:?}"),
    );
    let filled = |d: &Option<Draft>| {
        d.as_ref()
            .and_then(|d| d.proposal.as_ref())
            .is_some_and(|p| p.kcal > 0 && !p.items.is_empty())
    };
    r.check(
        "the AI's proposals: items and calories on both",
        filled(&pair) && filled(&single),
        format!(
            "pair {:?}, single {:?}",
            pair.as_ref()
                .and_then(|d| d.proposal.as_ref().map(|p| (p.title.clone(), p.kcal))),
            single
                .as_ref()
                .and_then(|d| d.proposal.as_ref().map(|p| (p.title.clone(), p.kcal)))
        ),
    );
    // The times of the photos made the drafts' times.
    if let (Some(p), Some(s)) = (&pair, &single) {
        let at = |ms: i64| {
            Timestamp::from_millisecond(ms)
                .ok()
                .map(|t| t.to_zoned_datetime(TimeZone::system()))
                .map(|z| hz_ui::fmt::Clock::hm(z.hour() as u16, z.minute() as u16))
        };
        let (b, pe, sy) = (
            at(plan[0].taken_ms),
            at(plan[1].taken_ms),
            at(plan[2].taken_ms),
        );
        r.check(
            "the drafts carry the photos' times (borscht–pelmeni, syrniki)",
            Some(p.from) == b && Some(p.to) == pe && Some(s.from) == sy,
            format!(
                "pair {}–{}, single {}; planned {b:?}–{pe:?}, {sy:?}",
                p.from.list(),
                p.to.list(),
                s.from.list()
            ),
        );
    }
    // A card scrolled to the top shows the pair (another device's cards may be above it).
    if let Some(id) = pair_id {
        crate::e2e_food::on_top(&mut r, id, cx).await;
    }
    r.settle(6, cx).await;
    r.shot("inbox-ready", cx);
    shot_dark(&mut r, "inbox-ready", cx).await;
    // A question without a default (NEEDS_ANSWER) is answered first: «Записать» needs it.
    for d in [&pair, &single].into_iter().flatten() {
        if d.status == Status::NeedsAnswer
            && let Some(opt) = d.question.as_ref().and_then(|q| q.options.first().cloned())
        {
            let id = d.id;
            crate::e2e_food::on_top(&mut r, id, cx).await;
            r.click(&format!("chip-{opt}"), cx).await;
            let answered_ok = r
                .wait("the answer re-ran the AI", 150, cx, |env, cx| {
                    find(env, cx, id).is_some_and(|d| d.status == Status::Ready)
                })
                .await;
            r.check(
                "NEEDS_ANSWER answered with its first option",
                answered_ok,
                opt,
            );
        }
    }

    // ---- «Записать» on the pair: the undo window and «Отменить», then for good.
    let mut my_meals: Vec<i64> = vec![];
    let mut pair_kcal = 0;
    if let Some(id) = pair_id {
        crate::e2e_food::on_top(&mut r, id, cx).await;
        r.click(&format!("draft-{id}-confirm"), cx).await;
        let (held, t) = r.read(cx, |env, cx| {
            (env.stores.inbox.read(cx).is_held(id), toast(env, cx))
        });
        r.check(
            "«Записать»: the card waits in its undo window with «Записал …»",
            held && t.as_deref().is_some_and(|t| t.starts_with("Записал")),
            format!("held {held}, toast {t:?}"),
        );
        r.shot("confirm-undo-window", cx);
        r.click("S13-undo", cx).await;
        r.pause(300, cx).await;
        let back = r.read(cx, |env, cx| visible_ids(env, cx).contains(&id));
        r.pause(1500, cx).await;
        let server = server_draft(id, cx).await;
        r.check(
            "«Отменить»: the card is back, nothing reached the server",
            back && server
                .as_ref()
                .is_some_and(|s| s.0 != pb::DraftStatus::Confirmed && s.2.is_empty()),
            format!("visible {back}, draft {server:?}"),
        );
        r.shot("confirm-undone", cx);
        // For good: its toast's 6 s end, ConfirmDraft goes.
        let now = r.read(cx, |env, cx| find(env, cx, id));
        pair_kcal = now
            .as_ref()
            .and_then(|d| d.proposal.as_ref())
            .map(|p| p.kcal)
            .unwrap_or(0);
        r.click(&format!("draft-{id}-confirm"), cx).await;
        let mut server = None;
        for _ in 0..60 {
            r.pause(500, cx).await;
            server = server_draft(id, cx).await;
            if server
                .as_ref()
                .is_some_and(|s| s.0 == pb::DraftStatus::Confirmed)
            {
                break;
            }
        }
        let meal = server.as_ref().and_then(|s| s.2.first().copied());
        let day = server_today(cx).await;
        let kcal = meal.and_then(|m| day.as_ref().and_then(|d| d.kcal_of(m)));
        r.check(
            "the pair confirmed: CONFIRMED with one meal, on today's server day at the card's count",
            meal.is_some()
                && server.as_ref().is_some_and(|s| s.2.len() == 1)
                && kcal.is_some_and(|k| (k - pair_kcal).abs() <= 1),
            format!("draft {server:?}, meal kcal {kcal:?}, card {pair_kcal}"),
        );
        my_meals.extend(meal);
        r.note("the pair confirmed", json!(now.as_ref().map(described)));
    }

    // ---- S16: the syrniki corrected in words, the AI's new count, «Записать».
    let mut single_kcal = 0;
    if let Some(s) = single.clone() {
        let id = s.id;
        let old = s.proposal.as_ref().map(|p| p.kcal).unwrap_or(0);
        let v0 = r
            .read(cx, |env, cx| find(env, cx, id))
            .map_or(s.version, |d| d.version);
        crate::e2e_food::on_top(&mut r, id, cx).await;
        if r.click(&format!("draft-{id}-correct"), cx).await {
            r.wait("S16", 10, cx, |env, cx| {
                route(env, cx) == Route::Draft { id }
            })
            .await;
            r.settle(4, cx).await;
            r.shot("draft", cx);
            r.click("S16-composer", cx).await;
            r.type_text(CORRECTION, cx).await;
            r.settle(1, cx).await;
            r.shot("draft-correction-typed", cx);
            r.press_enter(cx).await;
            r.pause(600, cx).await;
            r.shot("draft-recounting", cx);
            let amended = r
                .wait("the AI's answer to the correction", 180, cx, |env, cx| {
                    let busy = env
                        .stores
                        .capture
                        .read(cx)
                        .detail(id)
                        .is_some_and(|d| d.recounting);
                    !busy
                        && find(env, cx, id).is_some_and(|d| {
                            d.version > v0
                                && matches!(d.status, Status::Ready | Status::NeedsAnswer)
                        })
                })
                .await;
            r.settle(4, cx).await;
            let now = r.read(cx, |env, cx| find(env, cx, id));
            let new = now
                .as_ref()
                .and_then(|d| d.proposal.as_ref())
                .map(|p| p.kcal)
                .unwrap_or(0);
            let thread = r.read(cx, |env, cx| {
                env.stores.capture.read(cx).detail(id).map(|d| {
                    d.thread
                        .iter()
                        .map(|t| format!("{t:?}"))
                        .collect::<Vec<_>>()
                })
            });
            r.note(
                "the correction",
                json!({
                    "said": CORRECTION,
                    "before": described(&s),
                    "after": now.as_ref().map(described),
                    "thread": thread,
                }),
            );
            let ratio = if old > 0 { new as f64 / old as f64 } else { 0. };
            r.check(
                "S16 «это была половина порции»: the AI's new count is about half",
                amended && new > 0 && (0.3..=0.75).contains(&ratio),
                format!("{old} → {new} ккал ({:.0} %)", ratio * 100.),
            );
            r.shot("draft-corrected", cx);
            single_kcal = new;
            if r.click("S16-confirm", cx).await {
                r.wait("back in «Нашлось»", 10, cx, |env, cx| {
                    route(env, cx) == Route::Inbox
                })
                .await;
                let t = r.read(cx, toast);
                r.check(
                    "S16 «Записать»: back in «Нашлось» with «Записал …»",
                    t.as_deref().is_some_and(|t| t.starts_with("Записал")),
                    format!("{t:?}"),
                );
                r.settle(2, cx).await;
                r.shot("inbox-after-confirm", cx);
                let mut server = None;
                for _ in 0..60 {
                    r.pause(500, cx).await;
                    server = server_draft(id, cx).await;
                    if server
                        .as_ref()
                        .is_some_and(|s| s.0 == pb::DraftStatus::Confirmed)
                    {
                        break;
                    }
                }
                let meal = server.as_ref().and_then(|s| s.2.first().copied());
                let day = server_today(cx).await;
                let kcal = meal.and_then(|m| day.as_ref().and_then(|d| d.kcal_of(m)));
                r.check(
                    "the syrniki confirmed at their corrected count",
                    meal.is_some() && kcal.is_some_and(|k| (k - single_kcal).abs() <= 1),
                    format!("draft {server:?}, meal kcal {kcal:?}, S16 {single_kcal}"),
                );
                my_meals.extend(meal);
            }
        }
    }
    let after = server_today(cx).await.unwrap_or_default();
    r.note(
        "the server's day after the confirms",
        json!({"meals": after.meals, "kcal": after.kcal, "target": after.target, "water_ml": after.water}),
    );
    r.check(
        "the server's day has both meals at the counts the app showed",
        my_meals.len() == 2
            && after
                .kcal_of(my_meals[0])
                .is_some_and(|k| (k - pair_kcal).abs() <= 1)
            && after
                .kcal_of(my_meals[1])
                .is_some_and(|k| (k - single_kcal).abs() <= 1),
        format!(
            "my meals {my_meals:?} (pair {pair_kcal}, syrniki {single_kcal}), server {after:?}"
        ),
    );

    // ---- «Сегодня»: the meals and the plate as the server has them.
    go_tab(&mut r, "today", cx).await;
    let shown = r
        .wait("my meals on «Сегодня»", 30, cx, |env, cx| {
            let d = &env.stores.today.read(cx).day;
            my_meals.iter().all(|m| d.meals.iter().any(|x| x.id == *m))
        })
        .await;
    r.settle(6, cx).await;
    let server = server_today(cx).await.unwrap_or_default();
    let (plate, ids, rows) = r.read(cx, |env, cx| {
        let d = &env.stores.today.read(cx).day;
        (
            d.plate,
            d.meals.iter().map(|m| m.id).collect::<Vec<_>>(),
            d.meals
                .iter()
                .map(|m| format!("{} {} · {} ккал", m.at.list(), m.title, m.kcal))
                .collect::<Vec<_>>(),
        )
    });
    let server_ids: Vec<i64> = server.meals.iter().map(|m| m.0).collect();
    r.check(
        "«Сегодня»: my meals, the day's meals and the plate as the server has them",
        shown
            && ids == server_ids
            && plate.eaten == server.kcal
            && plate.effective == server.target
            && plate.base > 0,
        format!("plate {plate:?}, rows {rows:?}, server {server:?}"),
    );
    if let Some(m) = my_meals.first() {
        r.scroll_into_view(&format!("today-meal-{m}"), cx).await;
    }
    r.settle(3, cx).await;
    r.shot("today", cx);
    shot_dark(&mut r, "today", cx).await;

    // ---- «История»: today's summary, yesterday's S24, today's row back to «Сегодня».
    let today = r.read(cx, |env, cx| env.stores.history.read(cx).today);
    back_to_tabs(&mut r, cx).await;
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;
    if r.click("today-history", cx).await {
        let known = r
            .wait("S23's week", 20, cx, |env, cx| {
                env.stores.history.read(cx).summary(today).is_some()
            })
            .await;
        r.settle(4, cx).await;
        let server = server_today(cx).await.unwrap_or_default();
        let s = r.read(cx, |env, cx| {
            env.stores
                .history
                .read(cx)
                .summary(today)
                .map(|s| (s.eaten, s.entries, s.target))
        });
        r.check(
            "«История»: today with the meals",
            known
                && s.is_some_and(|(eaten, entries, _)| {
                    eaten == server.kcal && entries as usize == server.meals.len()
                }),
            format!("{s:?}, server {server:?}"),
        );
        r.shot("history", cx);
        // A finished day opens S24 (yesterday), today's row «Сегодня».
        let yesterday = today.yesterday().unwrap_or(today);
        if r.click(&format!("history-day-{yesterday}"), cx).await {
            let day = r
                .wait("S24 of yesterday", 20, cx, |env, cx| {
                    route(env, cx) == Route::Day { date: yesterday }
                        && env.stores.history.read(cx).detail(yesterday).is_some()
                })
                .await;
            r.settle(4, cx).await;
            let d = r.read(cx, |env, cx| {
                env.stores
                    .history
                    .read(cx)
                    .detail(yesterday)
                    .map(|d| (d.meals.len(), d.plate.eaten))
            });
            r.check("S24 opens yesterday from «История»", day, format!("{d:?}"));
            r.shot("history-yesterday", cx);
            r.click("top-back", cx).await;
            r.wait("back on S23", 10, cx, |env, cx| {
                route(env, cx) == Route::History
            })
            .await;
            r.settle(2, cx).await;
        }
        if r.click(&format!("history-day-{today}"), cx).await {
            let at_today = r
                .wait("today's row opens «Сегодня»", 10, cx, |env, cx| {
                    route(env, cx) == Route::Today
                })
                .await;
            r.check(
                "«История»: today's row opens «Сегодня»",
                at_today,
                String::new(),
            );
        }
    }

    // ---- «Графики»: the month's report ends with today's bar (the app's own: the server's ends yesterday).
    if go_tab(&mut r, "charts", cx).await {
        let rep = r
            .wait("GetReport of the month", 30, cx, |env, cx| {
                env.stores.charts.read(cx).report().is_some()
            })
            .await;
        r.settle(5, cx).await;
        let plate = r.read(cx, |env, cx| env.stores.today.read(cx).day.plate);
        let last = r.read(cx, |env, cx| {
            env.stores.charts.read(cx).report().map(|rep| {
                (
                    rep.to,
                    rep.calories
                        .days
                        .last()
                        .map(|b| (b.eaten, b.target, b.state)),
                    rep.norm,
                    rep.no_days(),
                )
            })
        });
        // An account without a finished day shows «Пока нет ни одного законченного дня» instead of the bars (S25).
        let bars_or_empty =
            last.is_some_and(|(_, _, _, empty)| empty != marks::bounds("charts-kcal").is_some());
        r.check(
            "«Графики»: the month ends with today's bar (not finished) at the plate's numbers",
            rep && bars_or_empty
                && last.is_some_and(|(to, bar, norm, _)| {
                    to == today
                        && bar.is_some_and(|(eaten, target, state)| {
                            eaten == plate.eaten
                                && target == plate.effective
                                && state == hz_ui::model::charts::BarState::Today
                        })
                        && norm > 0
                }),
            format!("{last:?}, plate {plate:?}"),
        );
        r.shot("charts", cx);
    }

    // ---- «Банк».
    if go_tab(&mut r, "bank", cx).await {
        let bank = r
            .wait("GetBank", 30, cx, |env, cx| {
                env.stores.bank.read(cx).bank.is_some()
            })
            .await;
        r.settle(4, cx).await;
        let plate = r.read(cx, |env, cx| env.stores.today.read(cx).day.plate);
        let b = r.read(cx, |env, cx| {
            env.stores
                .bank
                .read(cx)
                .bank
                .as_ref()
                .map(|b| (b.norm, b.days.first().map(|d| (d.date, d.effective()))))
        });
        r.check(
            "«Банк»: the norm, today first with the target the plate shows",
            bank && b.is_some_and(|(norm, first)| {
                norm == plate.base
                    && first.is_some_and(|(d, eff)| d == today && eff == plate.effective)
            }),
            format!("{b:?}, plate {plate:?}"),
        );
        r.shot("bank", cx);
    }

    // ---- Water: +250, +330, «Убрать последний»: my +250 stays.
    let mut my_water = 0;
    go_tab(&mut r, "today", cx).await;
    if r.click("today-water", cx).await {
        r.wait("S31", 10, cx, |env, cx| route(env, cx) == Route::Water)
            .await;
        r.wait("the day's water list", 15, cx, |env, cx| {
            !env.stores.water.read(cx).is_loading()
        })
        .await;
        r.settle(3, cx).await;
        let ids0: Vec<i64> = r.read(cx, |env, cx| {
            env.stores
                .water
                .read(cx)
                .entries()
                .iter()
                .map(|e| e.id)
                .collect()
        });
        let new_entries = |env: &Env, cx: &App| {
            env.stores
                .water
                .read(cx)
                .entries()
                .iter()
                .filter(|e| e.id > 0 && !ids0.contains(&e.id))
                .map(|e| (e.id, e.ml))
                .collect::<Vec<_>>()
        };
        r.click("water-add-250", cx).await;
        let added = r
            .wait("AddWater 250 answered", 20, cx, |env, cx| {
                new_entries(env, cx).iter().any(|e| e.1 == 250)
            })
            .await;
        let w1 = server_today(cx).await.unwrap_or_default();
        r.check(
            "water +250: the server's entry in S31's list",
            added,
            format!("new {:?}, server {} мл", r.read(cx, new_entries), w1.water),
        );
        r.settle(2, cx).await;
        r.shot("water-250", cx);
        r.click("water-add-330", cx).await;
        let both = r
            .wait("AddWater 330 answered", 20, cx, |env, cx| {
                new_entries(env, cx).iter().any(|e| e.1 == 330)
            })
            .await;
        r.click("water-undo-last", cx).await;
        let undone = r
            .wait("UndoLastWater answered", 20, cx, |env, cx| {
                let n = new_entries(env, cx);
                n.iter().any(|e| e.1 == 250) && !n.iter().any(|e| e.1 == 330)
            })
            .await;
        r.settle(2, cx).await;
        let (sum, entries) = r.read(cx, |env, cx| {
            let e = env.stores.water.read(cx).entries();
            (
                e.iter().map(|e| e.ml).sum::<i64>(),
                e.iter().map(|e| (e.id, e.ml)).collect::<Vec<_>>(),
            )
        });
        let w3 = server_today(cx).await.unwrap_or_default();
        r.check(
            "+330, then «Убрать последний»: the 330 gone, my 250 stays; S31 and the server agree",
            both && undone && sum == w3.water,
            format!("entries {entries:?} = {sum} мл, server {} мл", w3.water),
        );
        my_water = 250;
        r.shot("water", cx);
        r.click("top-back", cx).await;
        r.settle(2, cx).await;
    }

    // ---- S21: «Удалить приём» and «Вернуть»: the meal stays. (The water's toast goes first: it sits over the
    // last row.)
    no_toast(&mut r, 12, cx).await;
    if let Some(&id) = my_meals.first()
        && r.click(&format!("today-meal-{id}"), cx).await
    {
        r.wait("S21 with its meal", 15, cx, |env, cx| {
            env.stores.meals.read(cx).meal(id).is_some()
        })
        .await;
        r.settle(5, cx).await;
        r.shot("meal", cx);
        r.click("S21-menu", cx).await;
        r.pause(150, cx).await;
        r.shot("meal-menu", cx);
        r.click("S21-menu-delete", cx).await;
        r.pause(200, cx).await;
        let t = r.read(cx, toast);
        r.shot("meal-deleted-undo", cx);
        r.click("toast-action", cx).await;
        // Past the 8 s window: nothing was deleted.
        r.pause(9500, cx).await;
        let day = server_today(cx).await.unwrap_or_default();
        let shown = r.read(cx, |env, cx| {
            env.stores
                .today
                .read(cx)
                .day
                .meals
                .iter()
                .any(|m| m.id == id)
        });
        r.check(
            "S21 «Удалить приём» → «Вернуть»: the meal stays, on the server too",
            t.as_deref().is_some_and(|t| t.starts_with("Удалил"))
                && shown
                && day.kcal_of(id).is_some(),
            format!("toast {t:?}, on «Сегодня» {shown}, server {day:?}"),
        );
        back_to_tabs(&mut r, cx).await;
        r.shot("meal-kept", cx);
    }

    // ---- A meal in words: «Не еда» with «Вернуть», then «Удалить черновик» for good.
    let mut words_id = None;
    if go_tab(&mut r, "today", cx).await && r.click("tab-add", cx).await {
        let known: Vec<i64> = r.read(cx, |env, cx| {
            env.stores
                .inbox
                .read(cx)
                .drafts
                .iter()
                .map(|d| d.id)
                .collect()
        });
        r.settle(2, cx).await;
        r.click("S19-text", cx).await;
        r.settle(2, cx).await;
        r.click("S19-text-field", cx).await;
        r.type_text(WORDS, cx).await;
        r.settle(1, cx).await;
        r.shot("add-words", cx);
        r.click("S19-text-send", cx).await;
        let words = |env: &Env, cx: &App| {
            env.stores
                .inbox
                .read(cx)
                .drafts
                .iter()
                .find(|d| {
                    d.id > 0
                        && d.photo_count == 0
                        && !known.contains(&d.id)
                        && d.proposal
                            .as_ref()
                            .map(|p| p.title.to_lowercase())
                            .or_else(|| d.headline.as_ref().map(|h| h.to_lowercase()))
                            .is_none_or(|t| t.contains("торт"))
                })
                .cloned()
        };
        go_tab(&mut r, "inbox", cx).await;
        let came = r
            .wait("the AI's draft of the words", 150, cx, |env, cx| {
                words(env, cx).is_some_and(|d| answered(&d))
            })
            .await;
        r.settle(4, cx).await;
        let w = r.read(cx, words);
        r.note("the words", json!(w.as_ref().map(described)));
        r.check(
            "S19 «кусок торта» → a draft from the AI",
            came && w.as_ref().is_some_and(|d| d.proposal.is_some()),
            format!(
                "{:?}",
                w.as_ref().map(|d| (d.id, format!("{:?}", d.status)))
            ),
        );
        if let Some(d) = &w {
            crate::e2e_food::on_top(&mut r, d.id, cx).await;
        }
        r.settle(2, cx).await;
        r.shot("inbox-words", cx);
        if let Some(d) = w {
            let id = d.id;
            words_id = Some(id);
            // A swipe to the left: «Не еда», with «Вернуть».
            crate::e2e_food::pan(
                &mut r,
                &format!("S13-swipe-{id}"),
                &[(-30., 0.), (-90., 0.)],
                cx,
            )
            .await;
            let t = r.read(cx, toast);
            let gone = r.read(cx, |env, cx| !visible_ids(env, cx).contains(&id));
            r.shot("words-not-food", cx);
            r.click("S13-undo", cx).await;
            r.pause(300, cx).await;
            let back = r.read(cx, |env, cx| visible_ids(env, cx).contains(&id));
            r.check(
                "swipe left «Не еда» → «Вернуть»: the card is back",
                // A meal in words has no photo: the toast does not promise to keep one off the server.
                gone && back && t.as_deref() == Some("Не еда — убрал"),
                format!("toast {t:?}, gone {gone}, back {back}"),
            );
            // The card's menu (long press) → «Удалить черновик»; once its window ends the server has it REJECTED.
            r.pause(400, cx).await;
            crate::e2e_food::long_press(&mut r, &format!("S13-swipe-{id}"), 50, cx).await;
            r.pause(150, cx).await;
            r.shot("words-menu", cx);
            r.click("S13-menu-delete", cx).await;
            let t = r.read(cx, toast);
            let mut status = None;
            for _ in 0..40 {
                r.pause(400, cx).await;
                status = server_draft(id, cx).await.map(|s| s.0);
                if status == Some(pb::DraftStatus::Rejected) {
                    break;
                }
            }
            let card = r.read(cx, |env, cx| find(env, cx, id).is_some());
            r.check(
                "«Удалить черновик»: REJECTED on the server once its window ended, the card gone",
                t.as_deref() == Some("Убрал черновик")
                    && status == Some(pb::DraftStatus::Rejected)
                    && !card,
                format!("toast {t:?}, server {status:?}, card {card}"),
            );
            r.settle(2, cx).await;
            r.shot("words-removed", cx);
        }
    }

    // ---- Health got the meals (the desktop's memory store stands in for Apple Health).
    let written: Vec<String> = health.snapshot().meals.keys().cloned().collect();
    let synced = my_meals
        .iter()
        .all(|m| written.contains(&format!("hvatit:meal:{m}")));
    r.note("health meals written", json!(written));
    r.check(
        "Health: my meals written (hvatit:meal:<id>)",
        synced,
        format!("{written:?}"),
    );

    // ---- Settings.
    go_tab(&mut r, "today", cx).await;
    if r.click("today-avatar", cx).await {
        r.wait("S32", 10, cx, |env, cx| route(env, cx) == Route::Settings)
            .await;
        r.settle(5, cx).await;
        let (consent, auto) = r.read(cx, |env, cx| {
            let a = env.stores.account.read(cx);
            (a.me.ai_consent, a.settings.auto_import)
        });
        r.check(
            "S32: the consent and the automatic photos are on",
            consent && auto,
            format!("consent {consent}, auto {auto}"),
        );
        r.shot("settings", cx);
        r.scroll_into_view("settings-delete", cx).await;
        r.settle(2, cx).await;
        r.shot("settings-bottom", cx);
    }

    // ---- The phones' runs share the account: the deletion waits for it to be quiet and for them to be done.
    let mut mine_all = mine.clone();
    mine_all.extend(words_id);
    let (go, seen) = wait_quiet(&mut r, &mine_all, &my_meals, cx).await;
    r.note("before the deletion", seen.clone());
    r.note("my water", json!(my_water));
    if !go {
        r.check(
            "«Удалить аккаунт» at the end, once the other runs on the account were done",
            false,
            format!("not deleted: another run still uses the account ({seen})"),
        );
        tell("did NOT delete the account: another run still uses it");
        r.report();
        return false;
    }

    // ---- S34: the account deleted with the hold.
    let mut deleted = false;
    if r.read(cx, route) != Route::Settings {
        back_to_tabs(&mut r, cx).await;
        r.click("tab-today", cx).await;
        r.settle(2, cx).await;
        r.click("today-avatar", cx).await;
        r.settle(3, cx).await;
    }
    if r.click("settings-delete", cx).await {
        r.wait("S34", 10, cx, |env, cx| {
            route(env, cx) == Route::DeleteAccount
        })
        .await;
        let counted = r
            .wait("S34's count", 30, cx, |env, cx| {
                env.stores.account.read(cx).summary.is_some()
            })
            .await;
        r.settle(3, cx).await;
        let summary = r.read(cx, |env, cx| env.stores.account.read(cx).summary.clone());
        let server = server_today(cx).await.unwrap_or_default();
        r.check(
            "S34 counts what will go (at least today's meals)",
            counted
                && summary
                    .as_ref()
                    .is_some_and(|s| s.meals as usize >= server.meals.len()),
            format!("{summary:?}, today on the server {}", server.meals.len()),
        );
        r.shot("delete", cx);
        if crate::e2e_account::hold(&mut r, "delete-hold", 2300, cx).await {
            let out = r
                .wait("signed out after the deletion", 30, cx, |env, cx| {
                    env.stores.session.read(cx).gate == Gate::SignedOut
                })
                .await;
            let t = r.read(cx, toast);
            deleted = out && t.as_deref() == Some("Аккаунт удалён");
            r.check(
                "DeleteAccount → S01 with «Аккаунт удалён»",
                deleted,
                format!("{t:?}"),
            );
            if deleted {
                tell(
                    "deleted the account through «Удалить аккаунт» (a new empty one comes with the next login)",
                );
            }
            r.settle(3, cx).await;
            r.shot("deleted", cx);
        }
    }
    if !deleted {
        // Whatever went wrong before, the review account is not left full of this run's data.
        println!(
            "e2e prod: the deletion through the screen did not happen: deleting through the core"
        );
        let done = match cx.update(|cx| hz_ui::live::core(cx).cloned()) {
            Some(core) => core.session.delete_account().await.is_ok(),
            None => false,
        };
        r.note("deleted through the core", json!(done));
    }

    // ---- Signed in again: the server made a new, empty account.
    r.settle(2, cx).await;
    if !no_login && r.click("login", cx).await {
        let inside = r
            .wait("signed in again", 60, cx, |env, cx| {
                matches!(
                    env.stores.session.read(cx).gate,
                    Gate::Ready | Gate::Consent
                )
            })
            .await;
        let me2 =
            cx.update(|cx| hz_ui::live::core(cx).and_then(|c| c.session.state().me().cloned()));
        let day = server_today(cx).await;
        let (gate, consent) = r.read(cx, |env, cx| {
            (
                env.stores.session.read(cx).gate,
                env.stores.account.read(cx).me.ai_consent,
            )
        });
        r.check(
            "signed in again: a new account (another id), no consent, nothing today",
            inside
                && me2
                    .as_ref()
                    .is_some_and(|m| m.user_id != user_id && m.user_id != 0)
                && !consent
                && gate == Gate::Consent
                && day
                    .as_ref()
                    .is_some_and(|d| d.meals.is_empty() && d.water == 0),
            format!(
                "user {user_id} → {:?}, gate {gate:?}, consent {consent}, day {day:?}",
                me2.as_ref().map(|m| m.user_id)
            ),
        );
        r.settle(3, cx).await;
        r.shot("new-account", cx);
        // Out again: the new account stays empty, as the next login finds it.
        let env = r.env.clone();
        cx.update(|cx| env.stores.account.update(cx, |a, cx| a.sign_out(cx)));
        r.wait("signed out", 20, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::SignedOut
        })
        .await;
        r.settle(2, cx).await;
        r.shot("signed-out", cx);
    }
    r.note("duration_s", json!(started.elapsed().as_secs()));
    cx.background_executor()
        .timer(Duration::from_millis(200))
        .await;
    r.report();
    println!("e2e prod: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}

// ---------------------------------------------------------------------------------------------------------------
// The smoke
// ---------------------------------------------------------------------------------------------------------------

async fn smoke(mut r: Run, cx: &mut AsyncApp) -> bool {
    let out = r
        .wait("S01 on a fresh device", 30, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::SignedOut
        })
        .await;
    r.settle(3, cx).await;
    r.shot("prod-login", cx);
    if !out || !r.click("login", cx).await {
        r.report();
        return false;
    }
    let inside = r
        .wait("signed in through Keycloak", 60, cx, |env, cx| {
            matches!(
                env.stores.session.read(cx).gate,
                Gate::Ready | Gate::Consent | Gate::Pending
            )
        })
        .await;
    let (gate, name) = r.read(cx, |env, cx| {
        let s = env.stores.session.read(cx);
        (s.gate, s.name.clone())
    });
    r.check(
        "the review account is in",
        inside && gate == Gate::Ready,
        format!("{gate:?} «{name}»"),
    );
    r.settle(4, cx).await;
    // The onboarding of this fresh device, skipped without changing the account.
    for (mark, next) in [
        ("telegram-fresh", "S05"),
        ("photos-manual", "S08"),
        ("health-later", "S09"),
        ("notifications-none", "after S09"),
    ] {
        if marks::bounds(mark).is_some() {
            r.shot(&format!("prod-{mark}"), cx);
            r.click(mark, cx).await;
            r.settle(3, cx).await;
            println!("e2e prod: {mark} → {next}: {:?}", r.read(cx, route));
        }
    }
    if matches!(r.read(cx, route), Route::Targets(_)) {
        // The account has no norm: its wizard waits; the smoke leaves the profile alone.
        r.shot("prod-targets", cx);
        cx.update(|cx| {
            let env = r.env.clone();
            env.nav.update(cx, |n, cx| n.select(Tab::Today, cx))
        });
    }
    r.click("tab-today", cx).await;
    let day = r
        .wait("GetDay of today", 30, cx, |env, cx| {
            !env.stores.today.read(cx).day.date_label.is_empty()
                && !env.stores.today.read(cx).refreshing
        })
        .await;
    r.settle(6, cx).await;
    let today = r.read(cx, |env, cx| {
        let d = &env.stores.today.read(cx).day;
        (d.date_label.clone(), d.plate, d.meals.len())
    });
    r.check("«Сегодня» from production", day, format!("{today:?}"));
    // Without a norm: no macro card with nothing in it, and the water card has a goal to fill.
    let (macros, water, plate_base) = r.read(cx, |env, cx| {
        let d = &env.stores.today.read(cx).day;
        (d.macros.len(), d.water, d.plate.base)
    });
    r.check(
        "«Сегодня» without a norm: no empty macro card, a water goal",
        (plate_base > 0 || macros == 0) && water.goal_ml > 0,
        format!("macros {macros}, water {water:?}, base {plate_base}"),
    );
    r.shot("prod-today", cx);
    if r.click("tab-inbox", cx).await {
        let listed = r
            .wait("WatchDrafts' snapshot through Envoy", 40, cx, |env, cx| {
                !env.stores.inbox.read(cx).loading
            })
            .await;
        r.settle(8, cx).await;
        let n = r.read(cx, |env, cx| env.stores.inbox.read(cx).visible().len());
        r.check("«Нашлось» from production", listed, format!("{n} cards"));
        r.shot("prod-inbox", cx);
    }
    if r.click("tab-charts", cx).await {
        let rep = r
            .wait("GetReport", 30, cx, |env, cx| {
                env.stores.charts.read(cx).report().is_some()
            })
            .await;
        r.settle(4, cx).await;
        r.check("«Графики» from production", rep, String::new());
        r.shot("prod-charts", cx);
    }
    if r.click("tab-bank", cx).await {
        let bank = r
            .wait("GetBank", 30, cx, |env, cx| {
                let b = env.stores.bank.read(cx);
                b.bank.is_some() || b.no_targets
            })
            .await;
        r.settle(4, cx).await;
        let (has, none) = r.read(cx, |env, cx| {
            let b = env.stores.bank.read(cx);
            (b.bank.is_some(), b.no_targets)
        });
        // An account without a norm has no bank: «Нормы пока нет · Задать норму», no «норма обычная: 0 ккал».
        r.check(
            "«Банк» from production (its bank, or «Нормы пока нет» without a norm)",
            bank && (has || (none && marks::bounds("bank-targets").is_some())),
            format!("bank {has}, no norm {none}"),
        );
        r.shot("prod-bank", cx);
    }
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;
    if r.click("today-avatar", cx).await {
        r.settle(5, cx).await;
        r.shot("prod-settings", cx);
        if r.click("settings-logout", cx).await {
            r.settle(2, cx).await;
            r.click("logout-confirm", cx).await;
            let gone = r
                .wait("signed out", 20, cx, |env, cx| {
                    env.stores.session.read(cx).gate == Gate::SignedOut
                })
                .await;
            let tokens = cx
                .update(|cx| hz_ui::live::core(cx).map(|c| c.session.tokens().has_tokens()))
                .unwrap_or(true);
            r.check(
                "«Выйти»: S01, the tokens are gone",
                gone && !tokens,
                format!("tokens={tokens}"),
            );
            r.settle(3, cx).await;
            r.shot("prod-signed-out", cx);
        }
    }
    r.report();
    println!(
        "e2e prod smoke: {}",
        if r.failed { "FAILED" } else { "PASSED" }
    );
    !r.failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_note_tells_who_is_done() {
        let ios = "- 10:58 iOS (simulator «Hvatit E2E»): running since 10:43. Please do not delete the account \
                   before an «iOS: done» line here.";
        let s = status_of(ios, "iOS").unwrap();
        assert!(!says_done(&s), "asking for «iOS: done» is not being done");
        assert!(says_done(&status_of("- 11:40 iOS: done", "iOS").unwrap()));
        assert!(says_done(&status_of("- 11:40 iOS: Done.", "iOS").unwrap()));
        assert!(says_done(
            &status_of("- 11:40 iOS (simulator): done, the account is free", "iOS").unwrap()
        ));
        // The line that once let the account go too early.
        let first = "- 11:18 iOS: first run done (drafts 5 and 12 confirmed: meals 572, 577); a final clean run \
                     starts now on an erased simulator — please wait for «iOS: done»";
        assert!(!says_done(&status_of(first, "iOS").unwrap()));
        assert!(!says_done(
            &status_of("- 11:40 iOS: doneness unknown", "iOS").unwrap()
        ));
        assert_eq!(
            status_of("- iOS / Android runs: please append a line", "iOS"),
            None
        );
        assert_eq!(status_of("- 10:58 desktop: full run started", "iOS"), None);
    }

    #[test]
    fn exif_goes_in_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("hz-exif-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut buf = Vec::new();
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut io::Cursor::new(&mut buf), image::ImageFormat::Jpeg)
            .unwrap();
        let out = with_exif(&buf, "2026:12:26 07:05:00", "+01:00").unwrap();
        let p = dir.join("x.jpg");
        fs::write(&p, &out).unwrap();
        let ms = hz_core::fake::exif_taken_ms(&p, &TimeZone::UTC).unwrap();
        assert_eq!(ms, 1_798_265_100_000);
        // Twice: the old EXIF goes, one remains.
        let again = with_exif(&out, "2026:12:26 08:00:00", "+01:00").unwrap();
        fs::write(&p, &again).unwrap();
        assert_eq!(
            hz_core::fake::exif_taken_ms(&p, &TimeZone::UTC).unwrap(),
            1_798_268_400_000
        );
        assert_eq!(again.windows(6).filter(|w| w == b"Exif\0\0").count(), 1);
        assert!(image::load_from_memory(&again).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
