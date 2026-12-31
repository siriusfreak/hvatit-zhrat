use std::sync::Arc;

use super::*;
use crate::{
    Core, EventOutcome, Link,
    api::Backend,
    auth::{Http, KEY_TOKENS, SessionState, TokenSource, Tokens},
    fake,
    platform::{AppInfo, PlatformEvent, SecureStore},
    rt::block_on,
    storage::{
        CachedDay, HealthSyncState, KnownServer, NotifiedDrafts, PhotoQueue, ScanCursor, Settings,
        Store, Theme,
    },
    testing::{FakeBackend, FakeGrpc, Http1Only, Reply, SilentTcp},
};

fn addr(s: &str) -> ServerAddr {
    ServerAddr::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
}

#[test]
fn addresses_are_read_as_people_type_them() {
    let a = addr("hvatit.siriusfrk.me");
    assert_eq!(a.url(), "https://hvatit.siriusfrk.me");
    assert_eq!(a.host(), "hvatit.siriusfrk.me");
    assert!(!a.insecure() && !a.is_home());
    // Any case, spaces around, a default port, a trailing slash, a whole link: the origin stays.
    assert_eq!(
        addr(" HTTPS://Hvatit.Example.org:443/ ").url(),
        "https://hvatit.example.org"
    );
    assert_eq!(
        addr("https://hvatit.example.org:8443/join#code=K7QM-3XPV-9DNA").url(),
        "https://hvatit.example.org:8443"
    );
    assert_eq!(
        addr("hvatit.example.org/privacy?x=1").url(),
        "https://hvatit.example.org"
    );
    assert_eq!(
        addr("hvatit.example.org.").url(),
        "https://hvatit.example.org"
    );
    // A home address without a scheme is plain HTTP (no public certificate exists for it), with the warning.
    let lan = addr("192.168.1.10:9090");
    assert_eq!(lan.url(), "http://192.168.1.10:9090");
    assert_eq!(lan.host(), "192.168.1.10:9090");
    assert!(lan.insecure() && lan.is_home());
    assert_eq!(
        addr("http://192.168.1.10:9090/").url(),
        "http://192.168.1.10:9090"
    );
    // …unless the person said https.
    let tls_lan = addr("https://192.168.1.10");
    assert_eq!(tls_lan.url(), "https://192.168.1.10");
    assert!(!tls_lan.insecure());
    for (typed, url) in [
        ("nas:9090", "http://nas:9090"),
        ("localhost:9090", "http://localhost:9090"),
        ("hvatit.local:9090", "http://hvatit.local:9090"),
        ("server.lan", "http://server.lan"),
        ("hvatit.home.arpa", "http://hvatit.home.arpa"),
        ("box.internal:8080", "http://box.internal:8080"),
        ("10.0.0.5", "http://10.0.0.5"),
        ("172.31.255.1:9090", "http://172.31.255.1:9090"),
        ("169.254.10.1", "http://169.254.10.1"),
        ("127.0.0.1:59090", "http://127.0.0.1:59090"),
        ("nas:80", "http://nas"),
        ("[fd00::1]:9090", "http://[fd00::1]:9090"),
        ("http://[::1]:9090", "http://[::1]:9090"),
        ("http://[fe80::1]", "http://[fe80::1]"),
        (
            "http://[::ffff:192.168.0.2]:9090",
            "http://[::ffff:192.168.0.2]:9090",
        ),
    ] {
        let a = addr(typed);
        assert_eq!(a.url(), url, "{typed}");
        assert!(a.is_home(), "{typed}");
    }
    assert_eq!(addr("[fd00::1]:9090").host(), "[fd00::1]:9090");
    // A Cyrillic domain goes as punycode, reads as typed.
    let idn = addr("хватит.рф");
    assert!(idn.url().starts_with("https://xn--"), "{}", idn.url());
    assert_eq!(idn.host(), "хватит.рф");
    assert_eq!(addr("https://ХВАТИТ.РФ/").url(), idn.url());
}

#[test]
fn plain_http_is_for_the_home_network_only() {
    for typed in [
        "http://hvatit.example.org",
        "http://hvatit.example.org:9090",
        "http://8.8.8.8:9090",
        "http://100.128.0.1",
        "http://100.64.0.1",
        "http://100.101.102.103:9090",
        "http://172.32.0.1",
        "http://192.169.0.1",
        "http://[2001:db8::1]:9090",
    ] {
        assert_eq!(
            ServerAddr::parse(typed),
            Err(AddrError::Insecure),
            "{typed}"
        );
    }
    assert!(
        AddrError::Insecure
            .to_string()
            .contains("только для домашней сети")
    );
}

#[test]
fn what_is_not_an_address_says_why() {
    assert_eq!(ServerAddr::parse(""), Err(AddrError::Empty));
    assert_eq!(ServerAddr::parse("   "), Err(AddrError::Empty));
    for typed in [
        "hvatit example.org",
        "https://",
        "https://user:secret@hvatit.example.org",
        "https://a..b",
        "https://.example.org",
        "https://exa mple.org",
    ] {
        assert_eq!(
            ServerAddr::parse(typed),
            Err(AddrError::Malformed),
            "{typed}"
        );
    }
    assert_eq!(ServerAddr::parse("ftp://x.org"), Err(AddrError::Scheme));
    assert_eq!(ServerAddr::parse("grpc://x.org"), Err(AddrError::Scheme));
    for e in [
        AddrError::Empty,
        AddrError::Malformed,
        AddrError::Scheme,
        AddrError::Insecure,
    ] {
        assert!(crate::api::has_cyrillic(&e.to_string()), "{e:?}");
    }
}

#[test]
fn a_server_has_one_short_stable_key() {
    let k = addr("https://hvatit.example.org").key();
    assert_eq!(k.len(), 8);
    assert!(k.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(addr("HVATIT.example.org/").key(), k);
    assert_eq!(key_of("https://hvatit.example.org/"), k);
    assert_ne!(addr("https://other.example.org").key(), k);
    assert!(same_server(
        "https://hvatit.siriusfrk.me/",
        "HTTPS://hvatit.siriusfrk.me"
    ));
    assert!(!same_server("https://a.example", "https://b.example"));
}

#[test]
fn invite_codes_are_normalised_as_typed() {
    assert_eq!(normalize_invite("k7qm3xpv9dna"), "K7QM-3XPV-9DNA");
    assert_eq!(normalize_invite(" k7qm 3xpv-9dna "), "K7QM-3XPV-9DNA");
    assert_eq!(normalize_invite("K7QM-3XPV-9DNA-MORE"), "K7QM-3XPV-9DNA");
    assert_eq!(normalize_invite("k7qm3"), "K7QM-3");
    assert_eq!(normalize_invite("k7qm"), "K7QM");
    // Crockford's aliases fold, U and the rest are dropped.
    assert_eq!(normalize_invite("o1iluu"), "0111");
    assert!(invite_complete("K7QM-3XPV-9DNA"));
    assert!(!invite_complete("K7QM-3XPV-9DN"));
    assert!(!invite_complete(""));
}

#[test]
fn join_links_of_both_forms() {
    let j = parse_join(
        "ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Fhvatit.example.org&code=k7qm-3xpv-9dna",
    )
    .unwrap();
    assert_eq!(j.server, "https://hvatit.example.org");
    assert_eq!(j.code, "K7QM-3XPV-9DNA");
    // The `//` form some browsers make, the code in the fragment, no code at all.
    let j =
        parse_join("ru.siriusfrk.hvatit://join?server=http://192.168.1.10:9090#code=K7QM3XPV9DNA")
            .unwrap();
    assert_eq!(
        (j.server.as_str(), j.code.as_str()),
        ("http://192.168.1.10:9090", "K7QM-3XPV-9DNA")
    );
    let j = parse_join("ru.siriusfrk.hvatit:/join/?server=hvatit.example.org").unwrap();
    assert_eq!(
        (j.server.as_str(), j.code.as_str()),
        ("hvatit.example.org", "")
    );
    // The page's own address: its origin is the server.
    let j = parse_join("https://hvatit.example.org/join#code=K7QM-3XPV-9DNA").unwrap();
    assert_eq!(j.server, "https://hvatit.example.org");
    assert_eq!(j.code, "K7QM-3XPV-9DNA");
    let j = parse_join("https://hvatit.example.org:8443/join/?code=k7qm3xpv9dna").unwrap();
    assert_eq!(j.server, "https://hvatit.example.org:8443");
    assert_eq!(j.code, "K7QM-3XPV-9DNA");
    let j = parse_join("http://192.168.1.10:8080/join#code=K7QM-3XPV-9DNA").unwrap();
    assert_eq!(j.server, "http://192.168.1.10:8080");
    // The app's own form round-trips.
    let link = app_join_link("http://192.168.1.10:9090", "k7qm3xpv9dna");
    assert_eq!(
        link,
        "ru.siriusfrk.hvatit:/join?server=http%3A%2F%2F192.168.1.10%3A9090&code=K7QM-3XPV-9DNA"
    );
    assert_eq!(
        parse_join(&link),
        Some(JoinLink {
            server: "http://192.168.1.10:9090".into(),
            code: "K7QM-3XPV-9DNA".into(),
        })
    );
    // Not invites.
    for other in [
        "ru.siriusfrk.hvatit:/link?code=HZ7K-3MQ9",
        "ru.siriusfrk.hvatit:/oauth2/callback?code=x&state=y",
        "https://hvatit.example.org/joiner#code=x",
        "https://hvatit.example.org/link#code=HZ7K-3MQ9",
        "https:///join",
        "hvatit://inbox",
        "mailto:join",
        "",
    ] {
        assert_eq!(parse_join(other), None, "{other}");
    }
}

#[test]
fn modes_and_what_old_servers_leave_out() {
    assert_eq!(
        AuthMode::from_pb(pb::AuthMode::Local as i32, true),
        AuthMode::Local
    );
    assert_eq!(
        AuthMode::from_pb(pb::AuthMode::Oidc as i32, true),
        AuthMode::Oidc
    );
    assert_eq!(
        AuthMode::from_pb(pb::AuthMode::Off as i32, false),
        AuthMode::Off
    );
    // A server before ADR-0002: no mode, `enabled` decides.
    assert_eq!(AuthMode::from_pb(0, true), AuthMode::Oidc);
    assert_eq!(AuthMode::from_pb(0, false), AuthMode::Off);
    assert_eq!(AuthMode::from_pb(99, true), AuthMode::Oidc);
    let old = ServerInfo::from(&pb::GetServerInfoResponse {
        server_version: " 1.0.0 ".into(),
        api_revision: 1,
        min_app_revision: 1,
        ..Default::default()
    });
    assert_eq!(old.version, "1.0.0");
    assert_eq!(old.display_name(), "Хватит жрать");
    assert!(!old.update_required());
    let newer = ServerInfo::from(&pb::GetServerInfoResponse {
        min_app_revision: crate::API_REVISION + 1,
        instance_name: "Семейный дневник Ивановых".into(),
        ..Default::default()
    });
    assert!(newer.update_required());
    assert_eq!(newer.display_name(), "Семейный дневник Ивановых");
}

fn info(rev: i32, min: i32) -> pb::GetServerInfoResponse {
    pb::GetServerInfoResponse {
        server_version: "2.0.0".into(),
        api_revision: rev,
        min_app_revision: min,
        instance_name: "Семейный дневник Ивановых".into(),
        ai_provider: "OpenRouter (Qwen3-VL)".into(),
        operator_name: "Иван Иванов".into(),
        contact: "ivan@example.org".into(),
        auth_mode: pb::AuthMode::Local as i32,
        ..Default::default()
    }
}

fn local_auth() -> pb::GetAuthConfigResponse {
    pb::GetAuthConfigResponse {
        enabled: true,
        mode: pb::AuthMode::Local as i32,
        ..Default::default()
    }
}

#[test]
fn the_verdict_on_two_answers() {
    let a = addr("https://hvatit.example.org");
    let found = judge(&a, Ok(info(2, 1)), Ok(local_auth()), false)
        .unwrap()
        .unwrap();
    assert_eq!(found.mode, AuthMode::Local);
    assert_eq!(found.info.operator_name, "Иван Иванов");
    assert_eq!(found.issuer_host, "");
    // An OIDC server names its provider's host; an old one says no mode at all.
    let oidc = pb::GetAuthConfigResponse {
        enabled: true,
        issuer: "https://keycloak.example.org/auth/realms/master".into(),
        client_id: "hvatit".into(),
        ..Default::default()
    };
    let old_info = pb::GetServerInfoResponse {
        api_revision: 1,
        min_app_revision: 1,
        ..Default::default()
    };
    let found = judge(&a, Ok(old_info), Ok(oidc), false).unwrap().unwrap();
    assert_eq!(found.mode, AuthMode::Oidc);
    assert_eq!(found.issuer_host, "keycloak.example.org");
    // The config's mode is what the login acts on.
    let mut mixed = info(2, 1);
    mixed.auth_mode = pb::AuthMode::Oidc as i32;
    assert_eq!(
        judge(&a, Ok(mixed), Ok(local_auth()), false)
            .unwrap()
            .unwrap()
            .mode,
        AuthMode::Local
    );
    assert_eq!(
        judge(
            &a,
            Ok(info(9, crate::API_REVISION + 1)),
            Ok(local_auth()),
            false
        ),
        Err(ProbeError::UpdateRequired)
    );
    let foreign = [
        Status::unimplemented("unknown service hvatit.v1.AuthService"),
        Status::unimplemented("grpc-status header missing, mapped from HTTP status code 404"),
        Status::unknown("grpc-status header missing, mapped from HTTP status code 405"),
        Status::unknown("protocol error: missing grpc-status trailer, stream was terminated"),
    ];
    for st in foreign {
        assert_eq!(
            judge(&a, Err(st.clone()), Err(st.clone()), false),
            Err(ProbeError::NotHvatit),
            "{st:?}"
        );
    }
    let cert = Status::unavailable("transport error: invalid peer certificate: UnknownIssuer");
    assert_eq!(
        judge(&a, Err(cert.clone()), Err(cert), false),
        Err(ProbeError::Certificate)
    );
    let timeout = Status::deadline_exceeded("client-side deadline");
    assert_eq!(
        judge(&a, Err(timeout.clone()), Err(timeout.clone()), false),
        Err(ProbeError::Unreachable { home: false })
    );
    assert_eq!(
        judge(&addr("nas:9090"), Err(timeout.clone()), Err(timeout), false),
        Err(ProbeError::Unreachable { home: true })
    );
    // The connection broke under one call while the other went through: try again, not «not ours».
    assert_eq!(
        judge(
            &a,
            Ok(info(2, 1)),
            Err(Status::unavailable("connection reset")),
            false
        ),
        Err(ProbeError::Unreachable { home: false })
    );
    // Our server's own error, in its words.
    let ours = Status::internal("База данных недоступна, попробуй позже.");
    assert_eq!(
        judge(&a, Err(ours.clone()), Ok(local_auth()), false),
        Err(ProbeError::Server(
            "База данных недоступна, попробуй позже.".into()
        ))
    );
    // Only transport failures: decided by a TCP check.
    let refused = Status::unavailable("tcp connect error: Connection refused");
    assert_eq!(
        judge(&a, Err(refused.clone()), Err(refused), false),
        Ok(None)
    );
    for e in [
        ProbeError::Unreachable { home: true },
        ProbeError::Unreachable { home: false },
        ProbeError::NotHvatit,
        ProbeError::Certificate,
        ProbeError::UpdateRequired,
    ] {
        assert!(crate::api::has_cyrillic(&e.to_string()), "{e:?}");
    }
    assert!(
        ProbeError::Unreachable { home: true }
            .to_string()
            .contains("той же сети")
    );
}

fn oidc_auth(issuer: &str) -> pb::GetAuthConfigResponse {
    pb::GetAuthConfigResponse {
        enabled: true,
        issuer: issuer.into(),
        client_id: "hvatit".into(),
        mode: pb::AuthMode::Oidc as i32,
        ..Default::default()
    }
}

#[test]
fn the_login_is_as_safe_as_the_server_address() {
    let a = addr("https://hvatit.example.org");
    let ok = |issuer: &str| judge(&a, Ok(info(2, 1)), Ok(oidc_auth(issuer)), false);
    let found = ok("https://id.example.org/realms/x").unwrap().unwrap();
    assert!(!found.login_insecure);
    assert_eq!(found.issuer_host, "id.example.org");
    // Plain HTTP to the internet: codes and tokens would cross it in the clear.
    for issuer in [
        "http://id.example.org/realms/x",
        "http://8.8.8.8/realms/x",
        "http://100.64.0.1/realms/x",
    ] {
        assert_eq!(ok(issuer), Err(ProbeError::InsecureLogin), "{issuer}");
    }
    // On the home network: allowed, with the warning.
    let home = ok("http://keycloak.lan:8080/realms/x").unwrap().unwrap();
    assert!(home.login_insecure);
    assert_eq!(home.issuer_host, "keycloak.lan");
    // An OIDC server without an issuer (or with nonsense) cannot sign anyone in.
    for issuer in ["", "keycloak", "ftp://id.example.org"] {
        assert!(
            matches!(ok(issuer), Err(ProbeError::Server(m)) if m.contains("сервис входа")),
            "{issuer:?}"
        );
    }
    assert!(ProbeError::InsecureLogin.to_string().contains("https://"));
}

#[test]
fn a_development_server_is_used_only_at_home() {
    let off = pb::GetAuthConfigResponse {
        enabled: false,
        mode: pb::AuthMode::Off as i32,
        ..Default::default()
    };
    let public = addr("https://dev.example.org");
    // A release build refuses it on the internet…
    assert_eq!(
        judge(&public, Ok(info(2, 1)), Ok(off.clone()), false),
        Err(ProbeError::DevServer)
    );
    // …takes it at home (with the warning of the sheet), and a debug build anywhere.
    for (a, debug) in [
        (addr("http://127.0.0.1:59090"), false),
        (addr("nas:9090"), false),
        (public.clone(), true),
    ] {
        let found = judge(&a, Ok(info(2, 1)), Ok(off.clone()), debug)
            .unwrap()
            .unwrap();
        assert_eq!(found.mode, AuthMode::Off, "{a}");
    }
    assert!(!dev_allowed("https://dev.example.org", false));
    assert!(dev_allowed("https://dev.example.org", true));
    assert!(dev_allowed("http://127.0.0.1:1", false));
    assert!(dev_allowed("http://192.168.1.10:9090", false));
    assert!(!dev_allowed("", false));
    assert!(dev_server_refused().contains("домашней сети"));
    assert!(ProbeError::DevServer.to_string().contains("общий дневник"));
}

#[test]
fn urls_of_the_login_follow_the_rule_of_addresses() {
    assert_eq!(
        url_safety("https://id.example.org/x"),
        Ok(UrlSafety::Secure)
    );
    assert_eq!(url_safety("https://192.168.1.10"), Ok(UrlSafety::Secure));
    for home in [
        "http://localhost:8080/realms/t",
        "http://127.0.0.1:9/token",
        "http://10.0.0.5/x",
        "http://[fd00::1]:8080/x",
        "http://keycloak.local/x",
        "http://kc.home.arpa/x",
        "http://kc.internal/x",
        "http://keycloak/x",
    ] {
        assert_eq!(url_safety(home), Ok(UrlSafety::Home), "{home}");
    }
    for public in [
        "http://id.example.org/x",
        "http://100.100.100.100/x",
        "http://[2001:db8::1]/x",
    ] {
        assert_eq!(url_safety(public), Err(AddrError::Insecure), "{public}");
    }
    assert_eq!(url_safety("javascript:alert(1)"), Err(AddrError::Malformed));
    assert_eq!(url_safety("ftp://id.example.org"), Err(AddrError::Scheme));
    assert_eq!(url_safety("tel:+491234"), Err(AddrError::Malformed));
    assert_eq!(url_safety("not a url"), Err(AddrError::Malformed));
}

#[test]
fn domains_that_could_pass_for_others_stay_punycode() {
    let shown = |typed: &str| addr(typed).host();
    // Cyrillic as typed, Latin as typed.
    assert_eq!(shown("хватит.рф"), "хватит.рф");
    assert_eq!(shown("дневник.хватит.рф"), "дневник.хватит.рф");
    assert_eq!(shown("хватит.example.org"), "хватит.example.org");
    assert_eq!(shown("hvatit.example.org"), "hvatit.example.org");
    // Latin and Cyrillic letters in one label: «hvаtit» with a Cyrillic «а».
    let mixed = shown("hv\u{0430}tit.example.org");
    assert!(mixed.starts_with("xn--"), "{mixed}");
    // All of Cyrillic letters that look Latin, under a Latin top-level domain: «сосоа» reads as «cocoa».
    let cocoa = shown("\u{0441}\u{043E}\u{0441}\u{043E}\u{0430}.com");
    assert!(cocoa.starts_with("xn--"), "{cocoa}");
    // The same letters under a Cyrillic one read as they are.
    assert_eq!(
        shown("\u{0441}\u{043E}\u{0441}\u{043E}\u{0430}.рф"),
        "\u{0441}\u{043E}\u{0441}\u{043E}\u{0430}.рф"
    );
    // Another script, symbols: punycode.
    let greek = shown("\u{03B1}\u{03B2}\u{03B3}.example.org");
    assert!(greek.starts_with("xn--"), "{greek}");
    assert_eq!(display_domain("example.org"), "example.org");
}

#[test]
fn what_a_server_says_is_cleaned_for_the_screen() {
    assert_eq!(
        clean_text("  Семейный\n\tдневник  ", 60),
        "Семейный дневник"
    );
    // Bidi overrides, zero-width and control characters are dropped.
    assert_eq!(
        clean_text("hvatit\u{202E}em.krfsuiris\u{202C}", 60),
        "hvatitem.krfsuiris"
    );
    assert_eq!(clean_text("a\u{200B}b\u{0007}c\u{FEFF}", 60), "abc");
    // Long texts are cut with «…».
    let long = "д".repeat(100);
    let cut = clean_text(&long, 60);
    assert_eq!(cut.chars().count(), 60);
    assert!(cut.ends_with('…'));
    let info = ServerInfo::from(&pb::GetServerInfoResponse {
        instance_name: format!("Сервер\n{}", "я".repeat(200)),
        ai_provider: "OpenAI-совместимая модель\u{2066}(openrouter.ai)".into(),
        ..Default::default()
    });
    assert!(info.instance_name.chars().count() <= MAX_NAME);
    assert!(!info.instance_name.contains('\n'));
    assert_eq!(info.ai_provider, "OpenAI-совместимая модель(openrouter.ai)");
}

#[test]
fn the_import_from_telegram_exists_with_a_bot() {
    let with = |rev: i32, bot: &str| {
        ServerInfo::from(&pb::GetServerInfoResponse {
            api_revision: rev,
            telegram_bot: bot.into(),
            ..Default::default()
        })
        .telegram_import()
    };
    assert!(
        with(1, ""),
        "a server before ADR-0002 says nothing of its bot"
    );
    assert!(with(2, "hvatit_bot"));
    assert!(!with(2, ""), "a self-hosted server without a bot");
    assert!(!with(3, " "));
}

#[test]
fn codes_in_pasted_texts() {
    let invite = |t: &str| code_in_text(t, INVITE_SYMBOLS).map(|c| normalize_invite(&c));
    let k = Some("K7QM-3XPV-9DNA".to_string());
    // A join link of either form, as a whole or inside a message.
    assert_eq!(
        invite("https://hvatit.example.org/join#code=K7QM-3XPV-9DNA"),
        k
    );
    assert_eq!(
        invite("ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Fx.org&code=k7qm-3xpv-9dna"),
        k
    );
    // The app's own message («Поделиться ссылкой»), as a messenger copies it.
    let share = "Приглашение в «Семейный дневник»: https://dnevnik.example/join#code=K7QM-3XPV-9DNA\n\
                 Код: K7QM-3XPV-9DNA — действует до 2 января, один раз.";
    assert_eq!(invite(share), k);
    // A code written out in a message, without the link.
    assert_eq!(invite("Код: K7QM-3XPV-9DNA — действует до 2 января"), k);
    assert_eq!(invite("(k7qm-3xpv-9dna)."), k);
    // Only the code, typed or copied any way; a start of one.
    assert_eq!(invite(" k7qm 3xpv 9dna "), k);
    assert_eq!(invite("K7QM3XPV9DNA"), k);
    assert_eq!(invite("K7QM-3X"), Some("K7QM-3X".into()));
    // Not a code: another link, a sentence, too many symbols.
    for other in [
        "https://hvatit.example.org/privacy",
        "привет, как дела",
        "K7QM-3XPV-9DNA-ABCD",
        "K7QM3XPV9DNAX",
        "https://hvatit.example.org/join#code=",
        "",
    ] {
        assert_eq!(invite(other), None, "{other:?}");
    }
    // The bot's key (8 symbols): its link, or the key in its message; an invite's code is not a key.
    let key = |t: &str| code_in_text(t, 8);
    assert_eq!(
        key("https://hvatit.siriusfrk.me/link#code=HZ7K-3MQ9").as_deref(),
        Some("HZ7K-3MQ9")
    );
    assert_eq!(
        key("https://hvatit.siriusfrk.me/link?code=hz7k%2D3mq9&from=bot").as_deref(),
        Some("hz7k-3mq9")
    );
    assert_eq!(
        key("Ключ для приложения: 7K3M-Q9PX. Действует 15 минут.").as_deref(),
        Some("7K3M-Q9PX")
    );
    assert_eq!(key("K7QM-3XPV-9DNA"), None);
}

#[test]
fn the_server_in_a_pasted_message() {
    let share = "Приглашение в «Семейный дневник»: https://dnevnik.example/join#code=K7QM-3XPV-9DNA\n\
                 Код: K7QM-3XPV-9DNA — действует до 2 января, один раз.";
    assert_eq!(
        server_in_text(share),
        JoinLink {
            server: "https://dnevnik.example".into(),
            code: "K7QM-3XPV-9DNA".into()
        }
    );
    assert_eq!(
        server_in_text("Наш сервер: https://hvatit.example.org, заходи!").server,
        "https://hvatit.example.org"
    );
    assert_eq!(
        server_in_text("  hvatit.example.org  ").server,
        "hvatit.example.org"
    );
    assert_eq!(server_in_text("hvatit.example.org").code, "");
}

const SHORT: Duration = Duration::from_millis(1500);

fn probe_of(url: &str, timeout: Duration) -> Result<ServerProbe, ProbeError> {
    let a = addr(url);
    block_on(async move { probe(&a, "1.0.0 (7) ios", timeout).await })
}

#[test]
fn a_real_server_is_found_with_what_it_says() {
    let server = FakeGrpc::start(|path| match path {
        "/hvatit.v1.AuthService/GetServerInfo" => Reply::message(&info(2, 1)),
        "/hvatit.v1.AuthService/GetAuthConfig" => Reply::message(&local_auth()),
        _ => Reply::Status(Code::Unimplemented, "нет такого метода"),
    });
    let found = probe_of(&server.url, PROBE_TIMEOUT).unwrap();
    assert_eq!(found.mode, AuthMode::Local);
    assert_eq!(found.info.display_name(), "Семейный дневник Ивановых");
    assert_eq!(found.info.ai_provider, "OpenRouter (Qwen3-VL)");
    assert_eq!(found.info.contact, "ivan@example.org");
    assert_eq!(found.info.version, "2.0.0");
    assert_eq!(found.addr.url(), server.url);
    assert!(found.addr.insecure(), "a loopback server over plain HTTP");
}

#[test]
fn a_server_too_new_for_this_app_asks_for_an_update() {
    let server = FakeGrpc::start(|path| match path {
        "/hvatit.v1.AuthService/GetServerInfo" => Reply::message(&info(9, crate::API_REVISION + 1)),
        _ => Reply::message(&local_auth()),
    });
    assert_eq!(
        probe_of(&server.url, PROBE_TIMEOUT),
        Err(ProbeError::UpdateRequired)
    );
}

#[test]
fn other_grpc_services_and_websites_are_not_hvatit() {
    let grpc = FakeGrpc::start(|_| {
        Reply::Status(Code::Unimplemented, "unknown service hvatit.v1.AuthService")
    });
    assert_eq!(
        probe_of(&grpc.url, PROBE_TIMEOUT),
        Err(ProbeError::NotHvatit)
    );
    let site = FakeGrpc::start(|_| Reply::Http(404));
    assert_eq!(
        probe_of(&site.url, PROBE_TIMEOUT),
        Err(ProbeError::NotHvatit)
    );
    let teapot = FakeGrpc::start(|_| Reply::Http(418));
    assert_eq!(
        probe_of(&teapot.url, PROBE_TIMEOUT),
        Err(ProbeError::NotHvatit)
    );
    // A plain HTTP/1.1 server: the connection works, the protocol does not.
    let h1 = Http1Only::start();
    assert_eq!(probe_of(&h1.url, PROBE_TIMEOUT), Err(ProbeError::NotHvatit));
}

#[test]
fn no_answer_is_unreachable_within_the_timeout() {
    let started = std::time::Instant::now();
    assert_eq!(
        probe_of("http://127.0.0.1:9", PROBE_TIMEOUT),
        Err(ProbeError::Unreachable { home: true })
    );
    let silent = FakeGrpc::start(|_| Reply::Silent);
    assert_eq!(
        probe_of(&silent.url, SHORT),
        Err(ProbeError::Unreachable { home: true })
    );
    let mute = SilentTcp::start();
    assert_eq!(
        probe_of(&mute.url, SHORT),
        Err(ProbeError::Unreachable { home: true })
    );
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn the_device_names_itself_for_the_admin() {
    let mut i = AppInfo {
        platform: "ios".into(),
        device_model: "iPhone17,1".into(),
        os_version: "27.1".into(),
        ..Default::default()
    };
    assert_eq!(device_name(&i), "iPhone · iOS 27.1");
    i.device_model = "iPad16,3".into();
    assert_eq!(device_name(&i), "iPad · iOS 27.1");
    let a = AppInfo {
        platform: "android".into(),
        device_model: "Pixel 9".into(),
        os_version: "16".into(),
        ..Default::default()
    };
    assert_eq!(device_name(&a), "Pixel 9 · Android 16");
    let d = AppInfo {
        platform: "desktop".into(),
        ..Default::default()
    };
    assert_eq!(device_name(&d), "Компьютер");
}

// ---------------------------------------------------------------------------------------------------------------
// Switching the core's server
// ---------------------------------------------------------------------------------------------------------------

const OFFICIAL: &str = "https://official.example";
const FAMILY: &str = "https://family.example";

struct Rig {
    _dir: tempfile::TempDir,
    core: Core,
    backend: FakeBackend,
    store: Store,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let parts = fake::parts(dir.path(), OFFICIAL);
    let store = Store::open(dir.path()).unwrap();
    let backend = FakeBackend::new();
    backend.with(|s| s.server = OFFICIAL.into());
    let http = Http::new().unwrap();
    let tokens = TokenSource::new(http.clone(), parts.platform.secure.clone());
    let api = crate::api::Api::new(OFFICIAL, "1.0", Some(tokens.clone())).unwrap();
    let info = AppInfo {
        platform: "ios".into(),
        app_version: "1.0.0".into(),
        build: "7".into(),
        timezone: "Europe/Berlin".into(),
        installation_id: "inst-1".into(),
        data_dir: dir.path().to_path_buf(),
        ..Default::default()
    };
    let core = Core::assemble(
        parts.platform,
        info,
        store.clone(),
        api,
        Arc::new(backend.clone()),
        tokens,
        http,
    );
    Rig {
        _dir: dir,
        core,
        backend,
        store,
    }
}

fn restore(core: &Core) -> crate::auth::SessionView {
    let s = core.session.clone();
    block_on(async move { s.restore().await })
}

fn switch(core: &Core, url: &str) -> Result<crate::auth::SessionView, SwitchError> {
    let (c, a) = (core.clone(), addr(url));
    block_on(async move { c.switch_server(&a).await })
}

#[test]
fn the_server_changes_only_while_signed_out() {
    let r = rig();
    // A development server: signed in without a login.
    assert!(restore(&r.core).state.is_signed_in());
    assert!(matches!(
        switch(&r.core, FAMILY),
        Err(SwitchError::SignedIn)
    ));
    assert_eq!(r.core.server(), OFFICIAL);
    assert!(r.backend.with(|s| s.servers.is_empty()));
    let s = r.core.session.clone();
    block_on(async move { s.logout().await });
    assert!(switch(&r.core, FAMILY).is_ok());
}

#[test]
fn a_new_server_starts_from_scratch_but_keeps_the_app_settings() {
    let r = rig();
    restore(&r.core);
    let s = r.core.session.clone();
    block_on(async move { s.logout().await });
    // What the previous server left on the device.
    r.store
        .update::<Settings, _>(|s| {
            s.theme = Theme::Dark;
            s.reminders.water = false;
        })
        .unwrap();
    r.store
        .save(&PhotoQueue {
            done: [("asset-1".to_string(), 1)].into(),
            ..Default::default()
        })
        .unwrap();
    r.store
        .save(&ScanCursor {
            since_ms: 5,
            cursor: "c".into(),
            ..Default::default()
        })
        .unwrap();
    r.store
        .save(&NotifiedDrafts {
            ids: [(7, 1)].into(),
            ..Default::default()
        })
        .unwrap();
    r.store
        .save(&HealthSyncState {
            after_seq: 99,
            ..Default::default()
        })
        .unwrap();
    r.store
        .save(&CachedDay {
            date: "2026-12-26".into(),
            ..Default::default()
        })
        .unwrap();
    let secure = r.core.platform.secure.clone();
    block_on(async move {
        secure
            .set("pending_login".into(), "{\"stale\":true}".into())
            .await
            .unwrap()
    });
    r.backend.local_mode("K7QM-3XPV-9DNA", pb::Me::default());
    assert_eq!(r.core.health.sync_ids(), crate::health::SyncIds::classic());

    let view = switch(&r.core, "family.example/").unwrap();
    assert_eq!(view.server, FAMILY);
    assert_eq!(view.state, SessionState::SignedOut);
    assert_eq!(view.auth_mode, AuthMode::Local);
    assert_eq!(r.core.server(), FAMILY);
    assert_eq!(r.backend.server(), FAMILY);
    assert_eq!(r.store.load::<Settings>().server.as_deref(), Some(FAMILY));
    assert_eq!(r.store.load::<KnownServer>().url, FAMILY);
    assert_eq!(
        r.store.load::<KnownServer>().auth_mode,
        Some(AuthMode::Local)
    );
    // Gone: queues, cursors, notified drafts, the Health cursor, the caches, a pending login.
    assert_eq!(r.store.load::<PhotoQueue>(), PhotoQueue::default());
    assert_eq!(r.store.load::<ScanCursor>(), ScanCursor::default());
    assert!(r.store.load::<NotifiedDrafts>().ids.is_empty());
    assert_eq!(r.store.load::<HealthSyncState>().after_seq, 0);
    assert_eq!(r.store.load::<CachedDay>(), CachedDay::default());
    let secure = r.core.platform.secure.clone();
    assert_eq!(
        block_on(async move { secure.get("pending_login".into()).await.unwrap() }),
        None
    );
    // Kept: the app's own settings.
    let settings = r.store.load::<Settings>();
    assert_eq!(settings.theme, Theme::Dark);
    assert!(!settings.reminders.water);
    // Health ids of another server carry its key.
    let ids = r.core.health.sync_ids();
    assert_ne!(ids, crate::health::SyncIds::classic());
    assert_eq!(ids.meal(5), format!("hvatit:{}:meal:5", addr(FAMILY).key()));
    assert_eq!(crate::health::meal_id_of(&ids.meal(5)), Some(5));

    // Back to the build's own server: no choice is remembered, the classic ids again.
    let view = switch(&r.core, OFFICIAL).unwrap();
    assert_eq!(view.server, OFFICIAL);
    assert_eq!(r.store.load::<Settings>().server, None);
    assert_eq!(r.core.health.sync_ids(), crate::health::SyncIds::classic());
    assert!(r.core.on_default_server());
    assert_eq!(
        r.backend.with(|s| s.servers.clone()),
        vec![FAMILY.to_string(), OFFICIAL.to_string()]
    );
}

#[test]
fn a_join_link_opens_the_login_and_redeems_nothing() {
    let r = rig();
    let core = r.core.clone();
    let out = block_on(async move {
        core.handle_event(PlatformEvent::Deeplink {
            url:
                "ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Ffamily.example&code=K7QM-3XPV-9DNA"
                    .into(),
        })
        .await
    });
    assert_eq!(
        out,
        EventOutcome::Open(Link::Join(JoinLink {
            server: FAMILY.into(),
            code: "K7QM-3XPV-9DNA".into(),
        }))
    );
    assert!(
        !r.backend
            .calls()
            .iter()
            .any(|c| c == "RedeemInvite" || c == "GetAuthConfig"),
        "{:?}",
        r.backend.calls()
    );
    assert_eq!(
        r.core.server(),
        OFFICIAL,
        "the server changes only on «Войти»"
    );
}

fn tokens_json(access: &str) -> String {
    serde_json::to_string(&Tokens {
        access: access.into(),
        refresh: "rt".into(),
        expires_at: 4_000_000_000,
        ..Default::default()
    })
    .unwrap()
}

/// A data directory as an earlier run left it, then `Core::new` with `server` as the build's own.
fn start_core(dir: &std::path::Path, server: &str) -> (Core, Arc<dyn SecureStore>) {
    let parts = fake::parts(dir, server);
    let secure: Arc<dyn SecureStore> = parts.platform.secure.clone();
    let core = block_on(async move { Core::new(parts.platform).await }).unwrap();
    (core, secure)
}

fn stored_access(secure: &Arc<dyn SecureStore>) -> Option<String> {
    let secure = secure.clone();
    block_on(async move { secure.get(KEY_TOKENS.into()).await.unwrap() })
        .map(|j| serde_json::from_str::<Tokens>(&j).unwrap().access)
}

#[test]
fn state_left_for_another_server_is_wiped_at_start() {
    let dir = tempfile::tempdir().unwrap();
    // The first start of this version on a device of the old app: its session is the build's server's and stays.
    {
        let parts = fake::parts(dir.path(), OFFICIAL);
        let secure = parts.platform.secure.clone();
        block_on(async move {
            secure
                .set(KEY_TOKENS.into(), tokens_json("at-official"))
                .await
                .unwrap()
        });
    }
    Store::open(dir.path())
        .unwrap()
        .save(&HealthSyncState {
            after_seq: 42,
            ..Default::default()
        })
        .unwrap();
    let (core, secure) = start_core(dir.path(), OFFICIAL);
    assert_eq!(stored_access(&secure).as_deref(), Some("at-official"));
    assert_eq!(core.store.load::<KnownServer>().url, OFFICIAL);
    assert_eq!(core.store.load::<HealthSyncState>().after_seq, 42);
    drop(core);
    // The same data directory used with another server (the desktop's --server): nothing of the first goes there.
    let (core, secure) = start_core(dir.path(), FAMILY);
    assert_eq!(stored_access(&secure), None);
    assert_eq!(core.store.load::<HealthSyncState>().after_seq, 0);
    assert_eq!(core.store.load::<KnownServer>().url, FAMILY);
    assert_eq!(core.server(), FAMILY);
}

#[test]
fn a_build_without_a_server_starts_with_the_choice() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = start_core(dir.path(), "");
    assert_eq!(core.server(), "");
    assert!(!core.on_default_server());
    let view = restore(&core);
    assert_eq!(view.state, SessionState::SignedOut);
    assert_eq!(view.server, "");
    assert!(view.error.is_none());
    // A chosen server is used from then on (the next start too).
    let found = FakeGrpc::start(|path| match path {
        "/hvatit.v1.AuthService/GetServerInfo" => Reply::message(&info(2, 1)),
        _ => Reply::message(&local_auth()),
    });
    let view = switch(&core, &found.url).unwrap();
    assert_eq!(view.server, found.url);
    assert_eq!(view.auth_mode, AuthMode::Local);
    assert_eq!(
        view.server_info.as_ref().map(|i| i.instance_name.as_str()),
        Some("Семейный дневник Ивановых")
    );
    drop(core);
    let (core, _) = start_core(dir.path(), "");
    assert_eq!(core.server(), found.url);
    // A choice that no longer parses falls back to the build's own server.
    core.store
        .update::<Settings, _>(|s| s.server = Some("ftp://broken".into()))
        .unwrap();
    drop(core);
    let (core, _) = start_core(dir.path(), OFFICIAL);
    assert_eq!(core.server(), OFFICIAL);
    assert_eq!(core.store.load::<Settings>().server, None);
}
