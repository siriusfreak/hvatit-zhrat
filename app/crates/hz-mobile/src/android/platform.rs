//! The process's platform services: hz-core's `NativePlatform` (every `hz_core::platform` trait as an op of
//! `app/mobile/BRIDGE.md`) over the [`AndroidChannel`](super::AndroidChannel). The UI and headless runs share
//! it, and with it the event bus `nativeEvent` feeds.
use std::sync::{Arc, OnceLock};

use hz_core::native::NativePlatform;
use hz_core::platform::Platform;

static NATIVE: OnceLock<Arc<NativePlatform>> = OnceLock::new();

pub(crate) fn native() -> &'static Arc<NativePlatform> {
    NATIVE.get_or_init(|| NativePlatform::new(super::channel::shared()))
}

/// Every OS service for the core and the UI (the release server, or `HZ_SERVER` given at build time). e2e builds
/// sign the test account in without the Custom Tab when the launch Intent brought it (`super::e2e`).
pub(crate) fn shared() -> Platform {
    #[allow(unused_mut)]
    let mut platform = native().platform(hz_core::DEFAULT_SERVER);
    #[cfg(feature = "e2e")]
    {
        platform.auth = super::e2e::E2eAuth::wrap(platform.auth.clone());
    }
    platform
}
