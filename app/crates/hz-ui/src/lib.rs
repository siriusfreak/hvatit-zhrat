//! The UI of «Хватит жрать» (docs/app/DESIGN.md) in gpui's reactive model, shared by the desktop shell and the
//! iOS/Android shells.
//!
//! - [`design`]: tokens, type, theme; [`icons`] and [`Assets`]; [`components`]: everything of DESIGN.md §9;
//! - [`model`]: the view-models the screens render from; [`stores`]: the entities holding them and the
//!   [`stores::Backend`] seam; [`live`]: that seam over `hz_core` (the app for real); [`mock`]: the design's mock
//!   data and a backend that plays the server (the gallery, the tests, `hvatit --mock`);
//! - [`motion`]: springs, the odometer, water, photos that fly;
//! - [`shell`]: navigation, tab bar, dock, sheets, toasts, the route guard; [`screens`]: S01–S40;
//! - [`keyboard`]: the soft keyboard, the focused field in view over it;
//! - [`platform`]: the shell's services as globals (the OS bridge, [`Insets`]); [`photo`]: the photo cache;
//! - [`i18n`]: the interface's language (Russian, the reference, and English; docs/app/ADR-0003-i18n.md). Every
//!   text is `t!("…", "…")` / `tf!("…", "…", args)` (hz-core's macros, in scope in every module).
//!
//! The shells call [`init`] once, [`build_root`] for the window (the live app: the core starts behind S40) and
//! pass [`Assets`] to `Application::with_assets`; [`build_mock_root`] / [`build_root_with`] show the mock.

// `t!` / `tf!` of hz-core in every module (ADR-0003).
#[macro_use]
extern crate hz_core;

pub mod assets;
pub mod components;
pub mod design;
pub mod fmt;
pub mod i18n;
pub mod icons;
pub mod keyboard;
pub mod live;
pub mod marks;
pub mod mock;
pub mod model;
pub mod motion;
pub mod photo;
pub mod platform;
pub mod screens;
pub mod shell;
pub mod specimens;
pub mod stores;

use std::sync::Arc;

use gpui::{App, AppContext as _, Entity, Window};

pub use assets::Assets;
pub use platform::Insets;
pub use shell::{Env, routes::ScreenId};
pub use stores::Stores;

/// Called once per process before the first window: gpui-component, fonts, the palette, the platform services.
pub fn init(platform: hz_core::platform::Platform, cx: &mut App) {
    gpui_component::init(cx);
    design::init(cx);
    cx.set_global(platform::PlatformGlobal(platform));
    if !cx.has_global::<photo::Photos>() {
        photo::Photos::install(Arc::new(photo::MockPhotos), cx);
    }
}

/// The root view of a window: the live app ([`live::build_root`]): the stores filled from `hz_core::Core` (built
/// from the platform given to [`init`] while the splash is on screen), the navigation and the shell, wrapped in
/// gpui-component's `Root` (dialogs, inputs).
pub fn build_root(window: &mut Window, cx: &mut App) -> Entity<gpui_component::Root> {
    live::build_root(window, cx).0
}

/// The same around the design's mock (S01–S40 with the numbers of DESIGN.md §10, a backend that plays the
/// server): the desktop's `--mock`, the gallery.
pub fn build_mock_root(window: &mut Window, cx: &mut App) -> Entity<gpui_component::Root> {
    build_root_with(
        mock::MockStores::build(mock::Moment::Afternoon, cx),
        window,
        cx,
    )
    .0
}

/// The same around given stores, also returning the environment (the e2e driver and the gallery read it).
pub fn build_root_with(
    stores: Stores,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<gpui_component::Root>, Env) {
    let nav = cx.new(|_| shell::nav::Nav::default());
    let (view, env) = shell::root(stores, nav, window, cx);
    (
        cx.new(|cx| gpui_component::Root::new(view, window, cx)),
        env,
    )
}
