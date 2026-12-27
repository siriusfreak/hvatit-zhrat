//! logcat (tag `hvatit`) and a panic hook that reports there. Installed at the first entry into the library
//! (`nativeInit` from `App.onCreate`, or `android_main`), so headless runs log the same way as the UI.

use std::sync::Once;

static INIT: Once = Once::new();

pub(crate) fn init() {
    INIT.call_once(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("hvatit"),
        );
        std::panic::set_hook(Box::new(|info| {
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string panic payload".to_owned());
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            match info.location() {
                Some(loc) => log::error!(
                    "PANIC on {thread} at {}:{}:{}: {payload}",
                    loc.file(),
                    loc.line(),
                    loc.column()
                ),
                None => log::error!("PANIC on {thread}: {payload}"),
            }
        }));
    });
}
