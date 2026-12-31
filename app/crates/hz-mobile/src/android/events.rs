//! `NativeBridge.nativeEvent(json)` → the event bus of the platform (BRIDGE.md "Events"). The bus keeps what
//! arrives before the UI subscribes (a cold start from a notification tap or a deep link).

use hz_core::platform::PlatformEvent;
use serde_json::Value;

/// What a native event means for the shell.
#[derive(Debug, PartialEq)]
pub(crate) enum Routed {
    /// A BRIDGE.md event for the app.
    Event(PlatformEvent),
    /// Debug builds: `am start … --ez hz_selftest true` (or `--es hz_selftest_mode <mode>`), handled by the shell,
    /// never reaches the app.
    SelfTest(String),
}

pub(crate) fn parse(json: &str) -> Result<Routed, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| format!("bad event JSON: {e}"))?;
    match value.get("type").and_then(Value::as_str) {
        Some("selftest") => Ok(Routed::SelfTest(
            value
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("basic")
                .to_owned(),
        )),
        Some(t) => {
            let t = t.to_owned();
            serde_json::from_value::<PlatformEvent>(value)
                .map(Routed::Event)
                .map_err(|e| format!("event {t}: {e}"))
        }
        None => Err("event without a type".into()),
    }
}

pub(crate) fn dispatch(json: &str) {
    match parse(json) {
        Ok(Routed::Event(event)) => {
            log::info!("event {}", describe(&event));
            super::platform::native().events().publish(event);
        }
        Ok(Routed::SelfTest(mode)) => super::selftest::spawn(mode),
        Err(err) => log::warn!("{err}"),
    }
}

/// For logcat: no query strings (import keys, authorization codes), no file names.
pub(crate) fn describe(event: &PlatformEvent) -> String {
    match event {
        PlatformEvent::Deeplink { url } => format!("deeplink {}", redact(url)),
        PlatformEvent::Notification { id, action, .. } => format!("notification {id} {action}"),
        PlatformEvent::AuthRedirect { .. } => "auth_redirect".into(),
        PlatformEvent::PhotosChanged => "photos_changed".into(),
        PlatformEvent::Lifecycle { state } => format!("lifecycle {state}"),
        PlatformEvent::Share { paths } => format!("share {} image(s)", paths.len()),
        PlatformEvent::Shake => "shake".into(),
    }
}

pub(crate) fn redact(url: &str) -> String {
    match url.find(['?', '#']) {
        Some(i) => format!("{}?…", &url[..i]),
        None => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bridge_events() {
        assert_eq!(
            parse(r#"{"type":"deeplink","url":"ru.siriusfrk.hvatit:/link?code=TEST-1234"}"#)
                .unwrap(),
            Routed::Event(PlatformEvent::Deeplink {
                url: "ru.siriusfrk.hvatit:/link?code=TEST-1234".into()
            })
        );
        assert_eq!(
            parse(r#"{"type":"notification","id":"meal-1","payload":"hvatit://inbox","action":"open"}"#).unwrap(),
            Routed::Event(PlatformEvent::Notification {
                id: "meal-1".into(),
                payload: "hvatit://inbox".into(),
                action: "open".into()
            })
        );
        assert_eq!(
            parse(r#"{"type":"photos_changed"}"#).unwrap(),
            Routed::Event(PlatformEvent::PhotosChanged)
        );
        assert_eq!(
            parse(r#"{"type":"share","paths":["/c/a.jpg"]}"#).unwrap(),
            Routed::Event(PlatformEvent::Share {
                paths: vec!["/c/a.jpg".into()]
            })
        );
        assert_eq!(
            parse(r#"{"type":"selftest"}"#).unwrap(),
            Routed::SelfTest("basic".into())
        );
        assert_eq!(
            parse(r#"{"type":"selftest","mode":"health"}"#).unwrap(),
            Routed::SelfTest("health".into())
        );
        assert!(parse(r#"{"type":"nonsense"}"#).is_err());
        assert!(parse(r#"{"url":"x"}"#).is_err());
        assert!(parse("{").is_err());
    }

    /// Both forms of an invite (ADR-0002) arrive as `deeplink` events: the core routes them to the login.
    #[test]
    fn join_links_route_to_the_login() {
        for url in [
            "ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Fhvatit.example.org&code=K7QM-3XPV-9DNA",
            "https://hvatit.example.org/join#code=K7QM-3XPV-9DNA",
        ] {
            let json = serde_json::json!({ "type": "deeplink", "url": url }).to_string();
            let Ok(Routed::Event(PlatformEvent::Deeplink { url: got })) = parse(&json) else {
                panic!("{json}")
            };
            assert!(matches!(
                hz_core::app::parse_link(&got),
                hz_core::Link::Join(j) if j.code == "K7QM-3XPV-9DNA"
                    && j.server == "https://hvatit.example.org"
            ));
            assert!(!describe(&PlatformEvent::Deeplink { url: got }).contains("K7QM"));
        }
    }

    #[test]
    fn logs_never_show_queries() {
        assert_eq!(
            redact("ru.siriusfrk.hvatit:/link?code=TEST-1234"),
            "ru.siriusfrk.hvatit:/link?…"
        );
        assert_eq!(redact("hvatit://inbox"), "hvatit://inbox");
        assert_eq!(
            describe(&PlatformEvent::AuthRedirect {
                url: "ru.siriusfrk.hvatit:/oauth2/callback?code=secret".into()
            }),
            "auth_redirect"
        );
    }
}
