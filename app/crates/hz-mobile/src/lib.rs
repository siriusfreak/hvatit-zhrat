//! iOS and Android shell of «Хватит жрать»: gpui-mobile's entry points and the transport of the native bridge
//! (app/mobile/BRIDGE.md: a C ABI on iOS, JNI on Android) under hz-core's `NativePlatform`.
//! On the host it compiles to nothing (all deps are cfg-gated), so `cargo test --workspace` stays cheap.
#[cfg(target_os = "android")]
pub mod android;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod capture;
#[cfg(any(target_os = "ios", target_os = "android", test))]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
mod insets;
#[cfg(target_os = "ios")]
pub mod ios;
#[cfg(any(target_os = "ios", target_os = "android", test))]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
mod keyboard;
#[cfg(any(target_os = "ios", target_os = "android", test))]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
mod latest;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod system;
