//! `hvatit --gallery <dir> [--dark] [--locale en] [--screens S13,S17,C1] [--width 375,320]`: every screen of the spec with the
//! design's mock, saved as `<dir>/<S-number>-<slug>-<light|dark>.png` (`…-<light|dark>-en.png` in English: the
//! mock's English data), and the pages of the component sheet (`hz_ui::specimens`, `C1`…`C5`) as
//! `<dir>/<C-number>-<slug>-<light|dark>.png` (taller than a phone).
//!
//! The screens are drawn in a headless 390 × 844 window of gpui's test platform with the real macOS text system
//! and the Metal headless renderer (`HeadlessAppContext`, gpui test-support): the image comes out at the test
//! window's 2× scale (780 × 1688) whatever display the Mac has, and no GUI session is needed. The iPhone insets
//! and a simulated status bar frame each screen; motion is reduced, so every value is at its final state.
//!
//! `--width` draws the same screens at other phone widths (points; 430 = Pro Max, 390, 375 = mini/SE, 320 = the
//! narrowest the app supports) to check that everything fits: one pass per width, the files get a `-w<width>`
//! suffix (no suffix without `--width`). The height stays 844, or is `--height`: under 500 it is what the keyboard
//! leaves of a phone, so without the insets and the status bar's room (320 × 300: a zoomed SE). `--text 1.3` is the
//! system's text scale.
//!
//! `hvatit --motion <dir> [--dark]`: a film strip of `hz_ui::motion` (the odometer, a photo in flight, a pop, water) as
//! `<dir>/motion-<ms>.png`, and a check that nothing asks for frames once everything is at rest.

use std::{path::PathBuf, sync::Arc};

use gpui::{AnyWindowHandle, AppContext as _, HeadlessAppContext, px, size};
use hz_ui::{Env, Insets, ScreenId, design, photo::Photos, specimens};

/// What `--screens` names: screens of the spec and pages of the component sheet (everything when absent);
/// unknown names are reported and skipped.
fn pick(list: Option<&str>) -> (Vec<ScreenId>, Vec<specimens::Page>) {
    let Some(l) = list else {
        return (ScreenId::ALL.to_vec(), specimens::Page::ALL.to_vec());
    };
    let (mut screens, mut pages) = (vec![], vec![]);
    for s in l.split(',').filter(|s| !s.trim().is_empty()) {
        if let Some(id) = ScreenId::parse(s) {
            screens.push(id);
        } else if let Some(p) = specimens::Page::parse(s) {
            pages.push(p);
        } else {
            eprintln!("gallery: no screen {s}");
        }
    }
    (screens, pages)
}

/// Frames and background work until the photos of the screen are decoded and its transitions ended: timers run
/// on the test platform's virtual clock (advanced past `SCORE`), animations on the wall clock (the reduced-motion
/// fades of sheets and the scrim take 120 ms), so both are waited for.
fn settle(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for i in 0..40 {
        let _ = cx.update_window(window, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        });
        cx.run_until_parked();
        if i < 6 {
            cx.advance_clock(std::time::Duration::from_millis(200));
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        let pending = cx.update(|cx| Photos::pending(cx));
        // Photos arrive, then gpui decodes them in the background and draws them on the next frame.
        if pending == 0 && i >= 4 {
            break;
        }
    }
}

/// The film strip of the motion pieces; 1 when they still ask for frames after their end.
pub fn film(dir: PathBuf, dark: bool) -> i32 {
    use std::time::{Duration, Instant};
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("motion: {}: {e}", dir.display());
        return 2;
    }
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(hz_ui::Assets),
        gpui_platform::current_headless_renderer,
    );
    let platform =
        hz_core::fake::platform(crate::data_dir().join("gallery"), hz_core::DEFAULT_SERVER);
    cx.update(|cx| {
        hz_ui::init(platform, cx);
        let theme = if dark {
            design::ThemeChoice::Dark
        } else {
            design::ThemeChoice::Light
        };
        design::set_theme(theme, cx);
        // Also on a computer that asks for less motion.
        cx.set_reduce_motion(false);
    });
    let handle = match cx.open_window(size(px(300.), px(290.)), |_, cx| {
        cx.new(|_| specimens::MotionDemo::default())
    }) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("motion: window: {e:#}");
            return 2;
        }
    };
    let window: AnyWindowHandle = handle.into();
    settle(&mut cx, window);
    let _ = handle.update(&mut cx, |v, window, cx| v.go(window, cx));
    let start = Instant::now();
    for ms in [0, 80, 160, 260, 400, 500, 620, 760, 1000, 1600] {
        while start.elapsed() < Duration::from_millis(ms) {
            draw(&mut cx, window);
            std::thread::sleep(Duration::from_millis(8));
        }
        let path = dir.join(format!("motion-{ms:04}.png"));
        draw(&mut cx, window);
        if let Err(e) = cx
            .capture_screenshot(window)
            .and_then(|img| img.save(&path).map_err(Into::into))
        {
            eprintln!("motion: {}: {e:#}", path.display());
            return 1;
        }
    }
    // The water's surface drifts the longest: six seconds.
    while start.elapsed() < Duration::from_millis(7000) {
        draw(&mut cx, window);
        std::thread::sleep(Duration::from_millis(50));
    }
    let asked = hz_ui::motion::frames_asked();
    for _ in 0..5 {
        draw(&mut cx, window);
    }
    let more = hz_ui::motion::frames_asked() - asked;
    println!("motion: {asked} frames asked for, {more} after the end");
    (more > 0) as i32
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let _ = cx.update_window(window, |_, window, cx| {
        window.refresh();
        let arena = window.draw(cx);
        arena.clear(cx);
    });
    cx.run_until_parked();
}

/// The widths `--width` names (points, 240…1024); `None` = the plain 390 pass without a suffix.
pub fn widths(list: Option<&str>) -> Vec<Option<f32>> {
    let Some(l) = list else { return vec![None] };
    let w: Vec<Option<f32>> = l
        .split(',')
        .filter_map(|s| s.trim().parse::<f32>().ok())
        .filter(|w| (240.0..=1024.0).contains(w))
        .map(Some)
        .collect();
    if w.is_empty() { vec![None] } else { w }
}

pub fn run(
    dir: PathBuf,
    dark: bool,
    locale: hz_core::i18n::Locale,
    screens: Option<&str>,
    widths: &[Option<f32>],
    height: Option<f32>,
    text: Option<f32>,
) -> i32 {
    let mut failed = 0;
    for w in widths {
        failed += run_width(dir.clone(), dark, locale, screens, *w, height, text);
    }
    if failed == 0 { 0 } else { 1 }
}

fn run_width(
    dir: PathBuf,
    dark: bool,
    locale: hz_core::i18n::Locale,
    screens: Option<&str>,
    width: Option<f32>,
    height: Option<f32>,
    text: Option<f32>,
) -> i32 {
    let mut suffix = width.map(|w| format!("-w{w}")).unwrap_or_default();
    for (letter, v) in [("h", height), ("t", text)] {
        suffix += &v.map(|v| format!("-{letter}{v}")).unwrap_or_default();
    }
    let height = height.unwrap_or(844.);
    let width = width.unwrap_or(390.);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("gallery: {}: {e}", dir.display());
        return 2;
    }
    let (screens, pages) = pick(screens);
    if screens.is_empty() && pages.is_empty() {
        return 2;
    }
    let theme = match (dark, locale) {
        (false, hz_core::i18n::Locale::Ru) => "light",
        (true, hz_core::i18n::Locale::Ru) => "dark",
        (false, hz_core::i18n::Locale::En) => "light-en",
        (true, hz_core::i18n::Locale::En) => "dark-en",
    };
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        Arc::new(hz_ui::Assets),
        gpui_platform::current_headless_renderer,
    );
    let platform =
        hz_core::fake::platform(crate::data_dir().join("gallery"), hz_core::DEFAULT_SERVER);
    cx.update(|cx| {
        hz_ui::init(platform, cx);
        hz_ui::i18n::follow_system(locale, cx);
        design::set_reduce_motion(true, cx);
        let insets = if height < 500. {
            Insets::default()
        } else {
            Insets::IPHONE
        };
        hz_ui::platform::set_insets(insets, cx);
        design::set_text_scale(text.unwrap_or(1.), cx);
        design::set_theme(
            if dark {
                design::ThemeChoice::Dark
            } else {
                design::ThemeChoice::Light
            },
            cx,
        );
    });
    let stores = cx.update(|cx| hz_ui::mock::MockStores::build(hz_ui::mock::Moment::Afternoon, cx));
    let mut env: Option<Env> = None;
    let handle = match cx.open_window(size(px(width), px(height)), |window, cx| {
        let (root, e) = hz_ui::build_root_with(stores, window, cx);
        env = Some(e);
        root
    }) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("gallery: window: {e:#}");
            return 2;
        }
    };
    let Some(env) = env else { return 2 };
    let window: AnyWindowHandle = handle.into();
    let mut failed = 0;
    for id in screens {
        cx.update(|cx| hz_ui::mock::stage(id, &env.stores, &env.nav, cx));
        settle(&mut cx, window);
        let name = format!("{}-{}-{theme}{suffix}", id.code(), id.slug());
        let path = dir.join(format!("{name}.png"));
        match cx
            .capture_screenshot(window)
            .and_then(|img| img.save(&path).map_err(Into::into))
        {
            Ok(()) => println!("gallery: {}", path.display()),
            Err(e) => {
                failed += 1;
                eprintln!("gallery: {name}: {e:#}");
            }
        }
    }
    for page in pages {
        let opened = cx.open_window(size(px(width), px(page.height())), |window, cx| {
            specimens::root(page, window, cx)
        });
        let window: AnyWindowHandle = match opened {
            Ok(h) => h.into(),
            Err(e) => {
                failed += 1;
                eprintln!("gallery: {}: {e:#}", page.code());
                continue;
            }
        };
        settle(&mut cx, window);
        let name = format!("{}-{}-{theme}{suffix}", page.code(), page.slug());
        let path = dir.join(format!("{name}.png"));
        match cx
            .capture_screenshot(window)
            .and_then(|img| img.save(&path).map_err(Into::into))
        {
            Ok(()) => println!("gallery: {}", path.display()),
            Err(e) => {
                failed += 1;
                eprintln!("gallery: {name}: {e:#}");
            }
        }
    }
    if failed == 0 { 0 } else { 1 }
}
