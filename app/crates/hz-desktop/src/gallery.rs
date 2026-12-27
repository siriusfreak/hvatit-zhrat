//! `hvatit --gallery <dir> [--dark] [--screens S13,S17,C1]`: every screen of the spec with the design's mock,
//! saved as `<dir>/<S-number>-<slug>-<light|dark>.png`, and the pages of the component sheet
//! (`hz_ui::specimens`, `C1`…`C4`) as `<dir>/<C-number>-<slug>-<light|dark>.png` (taller than a phone).
//!
//! The screens are drawn in a headless 390 × 844 window of gpui's test platform with the real macOS text system
//! and the Metal headless renderer (`HeadlessAppContext`, gpui test-support): the image comes out at the test
//! window's 2× scale (780 × 1688) whatever display the Mac has, and no GUI session is needed. The iPhone insets
//! and a simulated status bar frame each screen; motion is reduced, so every value is at its final state.

use std::{path::PathBuf, sync::Arc};

use gpui::{AnyWindowHandle, HeadlessAppContext, px, size};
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

pub fn run(dir: PathBuf, dark: bool, screens: Option<&str>) -> i32 {
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("gallery: {}: {e}", dir.display());
        return 2;
    }
    let (screens, pages) = pick(screens);
    if screens.is_empty() && pages.is_empty() {
        return 2;
    }
    let theme = if dark { "dark" } else { "light" };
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
        design::set_reduce_motion(true, cx);
        hz_ui::platform::set_insets(Insets::IPHONE, cx);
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
    let handle = match cx.open_window(size(px(390.), px(844.)), |window, cx| {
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
        let name = format!("{}-{}-{theme}", id.code(), id.slug());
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
        let opened = cx.open_window(size(px(390.), px(page.height())), |window, cx| {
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
        let name = format!("{}-{}-{theme}", page.code(), page.slug());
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
