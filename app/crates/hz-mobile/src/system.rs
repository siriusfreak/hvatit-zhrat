//! What the system says of how things look, from the native side to hz-ui while the app runs: the dark theme (iOS;
//! gpui-mobile tells gpui of it only on Android) and «Reduce Motion» (iOS Accessibility; Android's animator duration
//! scale of 0, which «Remove animations» sets).

use gpui::{AnyWindowHandle, App, WindowAppearance};

use crate::latest::Latest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct System {
    /// None where gpui-mobile follows the theme itself.
    pub dark: Option<bool>,
    pub reduce_motion: bool,
}

static SYSTEM: Latest<System> = Latest::new();

/// Any thread.
pub(crate) fn publish(s: System) {
    SYSTEM.publish(s);
}

pub(crate) fn follow(window: AnyWindowHandle, cx: &mut App) {
    SYSTEM.follow(window, cx, |s, _, cx| {
        let now = hz_ui::design::appearance(cx);
        if let Some(dark) = s.dark {
            let system = if dark {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            };
            if system != now.system {
                hz_ui::design::follow(system, cx);
            }
        }
        if s.reduce_motion != now.reduce_motion {
            hz_ui::design::set_reduce_motion(s.reduce_motion, cx);
        }
    });
}
