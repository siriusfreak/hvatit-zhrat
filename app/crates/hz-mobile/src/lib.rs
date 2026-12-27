//! iOS and Android shell of «Хватит жрать»: gpui-mobile's entry points and the transport of the native bridge
//! (app/mobile/BRIDGE.md: a C ABI on iOS, JNI on Android) under hz-core's `NativePlatform`.
//! On the host it compiles to nothing (all deps are cfg-gated), so `cargo test --workspace` stays cheap.
#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "ios")]
pub mod ios;
