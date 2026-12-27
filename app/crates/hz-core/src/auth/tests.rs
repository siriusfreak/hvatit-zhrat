use std::sync::Arc;

use super::*;
use crate::{
    api::Api,
    fake::{self, MemorySecureStore, ScriptedAuthBrowser, query_param},
    platform::{AppInfo, PlatformError, SecureStore},
    rt::block_on,
    server::AuthMode,
    storage::Settings,
    testing::{FakeBackend, MockIdp},
};

#[test]
fn url_coding() {
    assert_eq!(
        enc("http://127.0.0.1:33420/callback"),
        "http%3A%2F%2F127.0.0.1%3A33420%2Fcallback"
    );
    assert_eq!(dec("a%20b+c%2F"), "a b c/");
    assert_eq!(dec("%zz%"), "%zz%");
    assert_eq!(dec("%D0%B0"), "а");
    // A percent before a multi-byte character must not panic.
    assert_eq!(dec("%Ж"), "%Ж");
}

#[test]
fn pkce_challenge_is_s256_of_verifier() {
    // RFC 7636 appendix B.
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

fn login_for(token_endpoint: &str) -> Login {
    Login {
        url: String::new(),
        redirect_uri: "x".into(),
        verifier: "v".into(),
        state: "s1".into(),
        token_endpoint: token_endpoint.into(),
        revocation_endpoint: String::new(),
        cfg: AuthConfig {
            enabled: true,
            issuer: "i".into(),
            client_id: "hvatit".into(),
            scopes: vec![],
            mode: AuthMode::Oidc,
        },
        created_at: now_s(),
    }
}

#[test]
fn finish_checks_state_and_errors() {
    let http = Http::new().unwrap();
    let l = login_for("http://127.0.0.1:9/token");
    block_on(async move {
        assert_eq!(
            l.finish(&http, "x?code=c&state=evil").await.unwrap_err(),
            AuthError::StateMismatch
        );
        assert_eq!(
            l.finish(&http, "x?error=access_denied&state=s1")
                .await
                .unwrap_err(),
            AuthError::Cancelled
        );
        assert!(matches!(
            l.finish(&http, "x?error=server_error&state=s1")
                .await
                .unwrap_err(),
            AuthError::Protocol(_)
        ));
        assert!(matches!(
            l.finish(&http, "x?state=s1").await.unwrap_err(),
            AuthError::Protocol(_)
        ));
        // Keycloak unreachable: a network error, never a sign-out.
        assert!(matches!(
            l.finish(&http, "x?code=c&state=s1").await.unwrap_err(),
            AuthError::Network(_)
        ));
    });
    let mut stale = login_for("t");
    stale.created_at = now_s() - PENDING_TTL_S - 1;
    assert!(stale.is_stale());
}

fn info() -> AppInfo {
    AppInfo {
        platform: "ios".into(),
        app_version: "1.0.0".into(),
        build: "7".into(),
        device_model: "iPhone17,1".into(),
        timezone: "Europe/Berlin".into(),
        installation_id: "inst-1".into(),
        ..Default::default()
    }
}

/// The browser step of a real login: reads the authorization URL, tells the IdP the challenge, redirects.
fn browser(idp: &MockIdp) -> ScriptedAuthBrowser {
    let st = idp.state();
    ScriptedAuthBrowser::new(crate::MOBILE_REDIRECT_URI, move |url| {
        assert_eq!(query_param(&url, "response_type").as_deref(), Some("code"));
        assert_eq!(query_param(&url, "client_id").as_deref(), Some("hvatit"));
        assert_eq!(
            query_param(&url, "code_challenge_method").as_deref(),
            Some("S256")
        );
        assert_eq!(
            query_param(&url, "scope").as_deref(),
            Some("openid profile offline_access")
        );
        let redirect = query_param(&url, "redirect_uri").unwrap();
        assert_eq!(redirect, crate::MOBILE_REDIRECT_URI);
        let state = query_param(&url, "state").unwrap();
        st.lock().unwrap().challenge = query_param(&url, "code_challenge");
        let code = st.lock().unwrap().code.clone();
        Ok(format!(
            "{redirect}?state={state}&session_state=x&code={code}"
        ))
    })
}

struct Rig {
    _dir: tempfile::TempDir,
    idp: MockIdp,
    backend: FakeBackend,
    secure: Arc<MemorySecureStore>,
    store: Store,
    parts: fake::FakeParts,
    session: Session,
}

fn rig(auth: impl FnOnce(&MockIdp) -> Arc<dyn crate::platform::AuthBrowser>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let idp = MockIdp::start();
    let backend = FakeBackend::new();
    backend.with(|s| {
        s.auth = pb::GetAuthConfigResponse {
            enabled: true,
            issuer: idp.issuer.clone(),
            client_id: "hvatit".into(),
            scopes: vec!["openid".into(), "profile".into(), "offline_access".into()],
            ..Default::default()
        };
        s.me.user_id = 42;
        s.me.timezone = "Europe/Moscow".into();
    });
    let secure = Arc::new(MemorySecureStore::new());
    let mut parts = fake::parts(dir.path(), "http://127.0.0.1:1");
    parts.platform.auth = auth(&idp);
    parts.platform.secure = secure.clone();
    let store = Store::open(dir.path()).unwrap();
    let http = Http::new().unwrap();
    let tokens = TokenSource::new(http.clone(), secure.clone());
    let session = Session::new(
        parts.platform.clone(),
        info(),
        store.clone(),
        Arc::new(backend.clone()),
        tokens,
        http,
    );
    Rig {
        _dir: dir,
        idp,
        backend,
        secure,
        store,
        parts,
        session,
    }
}

#[test]
fn full_login_refresh_and_logout() {
    let r = rig(|idp| Arc::new(browser(idp)));
    // No tokens: signed out, the login settings are known.
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(v.auth_enabled);
    assert_eq!(r.session.auth_config().unwrap().client_id, "hvatit");

    let v = block_on({
        let s = r.session.clone();
        async move { s.login().await }
    });
    let SessionState::SignedIn { me } = &v.state else {
        panic!("{v:?}")
    };
    assert_eq!(me.user_id, 42);
    // The device zone was pushed to the server, the device registered once.
    assert_eq!(me.timezone, "Europe/Berlin");
    assert_eq!(r.backend.with(|s| s.devices.len()), 1);
    let dev = r.backend.with(|s| s.devices[0].clone());
    assert_eq!(
        (
            dev.platform,
            dev.installation_id.as_str(),
            dev.app_version.as_str()
        ),
        (pb::Platform::Ios as i32, "inst-1", "1.0.0 (7)")
    );
    // PKCE was verified by the IdP (challenge set by the browser), tokens persisted, pending login gone.
    assert_eq!(r.idp.grants("authorization_code"), 1);
    let stored: Tokens = serde_json::from_str(&r.secure.value(KEY_TOKENS).unwrap()).unwrap();
    assert_eq!(
        (stored.access.as_str(), stored.refresh.as_str()),
        ("at-1", "rt-1")
    );
    assert!(stored.revocation_endpoint.ends_with("/revoke"));
    assert!(r.secure.value(KEY_PENDING_LOGIN).is_none());
    let cached = r.store.load::<CachedMe>();
    assert_eq!(cached.me().unwrap().user_id, 42);

    // Refresh with rotation once the access token is about to expire.
    r.idp.with(|s| s.rotate = true);
    let ts = r.session.tokens().clone();
    let token = block_on({
        let ts = ts.clone();
        async move {
            let mut t = ts.snapshot().await.unwrap();
            t.expires_at = now_s() + 5;
            ts.set(t).await.unwrap();
            ts.bearer().await
        }
    })
    .unwrap();
    assert_eq!(token.as_deref(), Some("at-2"));
    let stored: Tokens = serde_json::from_str(&r.secure.value(KEY_TOKENS).unwrap()).unwrap();
    assert_eq!(stored.refresh, "rt-2");
    // A second restore does not register the device again.
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert_eq!(r.backend.with(|s| s.devices.len()), 1);

    // Logout revokes the current refresh token and wipes the person's state.
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = true)
        .unwrap();
    let v = block_on({
        let s = r.session.clone();
        async move { s.logout().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert_eq!(r.idp.with(|s| s.revoked.clone()), vec!["rt-2".to_string()]);
    assert!(r.secure.value(KEY_TOKENS).is_none());
    assert!(!r.store.load::<Settings>().auto_import.enabled);
    assert!(r.store.load::<CachedMe>().me().is_none());
    assert!(r.parts.notifier.snapshot().cancelled >= 1);
    assert!(!ts.has_tokens());
}

#[test]
fn rotation_is_safe_across_two_instances() {
    let idp = MockIdp::start();
    idp.with(|s| {
        s.rotate = true;
        s.valid_refresh = vec!["rt-0".into()];
    });
    let secure: Arc<dyn SecureStore> = Arc::new(MemorySecureStore::new());
    let http = Http::new().unwrap();
    let expired = Tokens {
        access: "at-0".into(),
        refresh: "rt-0".into(),
        expires_at: now_s() - 10,
        client_id: "hvatit".into(),
        token_endpoint: format!("{}/token", idp.issuer),
        obtained_at: now_s() - 1000,
        ..Default::default()
    };
    let (a, b) = (
        TokenSource::new(http.clone(), secure.clone()),
        TokenSource::new(http, secure.clone()),
    );
    block_on({
        let (a, b, t) = (a.clone(), b.clone(), expired.clone());
        async move {
            a.set(t.clone()).await.unwrap();
            assert!(b.load().await.unwrap());
            // The UI's instance refreshes (rt-0 → rt-1); the background's instance still holds rt-0 in memory.
            assert_eq!(a.bearer().await.unwrap().as_deref(), Some("at-1"));
            // It adopts the stored copy instead of spending the revoked rt-0.
            assert_eq!(b.bearer().await.unwrap().as_deref(), Some("at-1"));
        }
    });
    assert_eq!(idp.grants("refresh_token"), 1);
}

#[test]
fn concurrent_callers_refresh_once() {
    let idp = MockIdp::start();
    idp.with(|s| s.valid_refresh = vec!["rt-0".into()]);
    let secure: Arc<dyn SecureStore> = Arc::new(MemorySecureStore::new());
    let ts = TokenSource::new(Http::new().unwrap(), secure);
    let t = Tokens {
        access: "old".into(),
        refresh: "rt-0".into(),
        expires_at: now_s(),
        client_id: "hvatit".into(),
        token_endpoint: format!("{}/token", idp.issuer),
        ..Default::default()
    };
    let got = block_on({
        let ts = ts.clone();
        async move {
            ts.set(t).await.unwrap();
            let calls: Vec<_> = (0..5).map(|_| ts.bearer()).collect();
            futures::future::join_all(calls).await
        }
    });
    assert!(
        got.iter()
            .all(|r| r.as_ref().unwrap().as_deref() == Some("at-1")),
        "{got:?}"
    );
    assert_eq!(idp.grants("refresh_token"), 1);
    // Without rotation the refresh token is kept.
    let kept = block_on({
        let ts = ts.clone();
        async move { ts.snapshot().await.unwrap().refresh }
    });
    assert_eq!(kept, "rt-0");
}

#[test]
fn refused_refresh_signs_out_and_fires_the_hook() {
    let r = rig(|idp| Arc::new(browser(idp)));
    block_on({
        let s = r.session.clone();
        async move {
            s.restore().await;
            s.login().await;
        }
    });
    assert!(r.session.state().is_signed_in());
    r.idp.with(|s| s.reject_refresh = true);
    // The Api's hook goes to the session (as Core wires it).
    let api = Api::new(
        "http://127.0.0.1:9",
        "1.0",
        Some(r.session.tokens().clone()),
    )
    .unwrap();
    let weak = r.session.downgrade();
    api.set_on_auth_lost(move || {
        if let Some(s) = weak.upgrade() {
            s.auth_lost();
        }
    });
    let err = block_on({
        let (ts, api) = (r.session.tokens().clone(), api.clone());
        async move {
            let mut t = ts.snapshot().await.unwrap();
            t.expires_at = 0;
            ts.set(t).await.unwrap();
            api.fresh_clients().await.map(|_| ())
        }
    })
    .unwrap_err();
    assert!(err.is_unauthenticated(), "{err:?}");
    assert_eq!(r.session.state(), SessionState::SignedOut);
    assert!(r.session.view().error.unwrap().contains("Сессия истекла"));
    assert!(r.secure.value(KEY_TOKENS).is_none());
    assert!(!r.session.tokens().has_tokens());
}

#[test]
fn api_retries_once_after_unauthenticated_with_a_fresh_token() {
    let idp = MockIdp::start();
    idp.with(|s| s.valid_refresh = vec!["rt-0".into()]);
    let secure: Arc<dyn SecureStore> = Arc::new(MemorySecureStore::new());
    let ts = TokenSource::new(Http::new().unwrap(), secure);
    block_on({
        let ts = ts.clone();
        let t = Tokens {
            access: "valid-looking".into(),
            refresh: "rt-0".into(),
            expires_at: now_s() + 600,
            client_id: "hvatit".into(),
            token_endpoint: format!("{}/token", idp.issuer),
            ..Default::default()
        };
        async move { ts.set(t).await.unwrap() }
    });
    let api = Api::new("http://127.0.0.1:9", "1.0", Some(ts.clone())).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = block_on({
        let (api, calls, seen) = (api.clone(), calls.clone(), seen.clone());
        async move {
            api.unary(pb::GetMeRequest {}, move |c, r| {
                let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                seen.lock()
                    .unwrap()
                    .push((c.bearer_value(), r.metadata().get("grpc-timeout").is_some()));
                async move {
                    if n == 0 {
                        Err(tonic::Status::unauthenticated("token expired"))
                    } else {
                        Ok(tonic::Response::new(pb::GetMeResponse {
                            me: Some(pb::Me {
                                user_id: 7,
                                ..Default::default()
                            }),
                        }))
                    }
                }
            })
            .await
        }
    })
    .unwrap();
    assert_eq!(out.me.unwrap().user_id, 7);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0], (Some("Bearer valid-looking".to_string()), true));
    assert_eq!(seen[1], (Some("Bearer at-1".to_string()), true));
    assert_eq!(idp.grants("refresh_token"), 1);
    // A second UNAUTHENTICATED is not retried again.
    let calls2 = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let err = block_on({
        let (api, calls2) = (api.clone(), calls2.clone());
        async move {
            api.unary(pb::GetMeRequest {}, move |_c, _r| {
                calls2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    Err::<tonic::Response<pb::GetMeResponse>, _>(tonic::Status::unauthenticated(
                        "нужно войти",
                    ))
                }
            })
            .await
        }
    })
    .unwrap_err();
    assert_eq!(calls2.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(err.is_unauthenticated());
    assert_eq!(err.message, "нужно войти");
}

#[test]
fn a_redirect_after_a_killed_process_is_redeemed() {
    let r = rig(|_| {
        Arc::new(ScriptedAuthBrowser::new(crate::MOBILE_REDIRECT_URI, |_| {
            Err(PlatformError::internal("unused"))
        }))
    });
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    // The previous process started the login and died with the browser open.
    let cfg = r.session.auth_config().unwrap();
    let login = block_on(async move {
        Login::start(&Http::new().unwrap(), &cfg, crate::MOBILE_REDIRECT_URI).await
    })
    .unwrap();
    r.secure.value(KEY_PENDING_LOGIN);
    block_on({
        let (secure, json) = (r.secure.clone(), serde_json::to_string(&login).unwrap());
        async move { secure.set(KEY_PENDING_LOGIN.into(), json).await.unwrap() }
    });
    r.idp
        .with(|s| s.challenge = query_param(&login.url, "code_challenge"));
    let state = query_param(&login.url, "state").unwrap();
    let v = block_on({
        let s = r.session.clone();
        async move {
            s.complete_redirect(format!(
                "ru.siriusfrk.hvatit:/oauth2/callback?code=the-code&state={state}"
            ))
            .await
        }
    });
    assert!(v.state.is_signed_in(), "{v:?}");
    assert!(r.secure.value(KEY_PENDING_LOGIN).is_none());
    // Without a pending login a stray redirect does nothing harmful.
    let v = block_on({
        let s = r.session.clone();
        async move {
            s.complete_redirect("ru.siriusfrk.hvatit:/oauth2/callback?code=x&state=y".into())
                .await
        }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(v.error.is_some());
}

#[test]
fn cancelled_login_returns_quietly() {
    let r = rig(|_| {
        Arc::new(ScriptedAuthBrowser::new(crate::MOBILE_REDIRECT_URI, |_| {
            Err(PlatformError::new(ErrorCode::Cancelled, "closed"))
        }))
    });
    let v = block_on({
        let s = r.session.clone();
        async move {
            s.restore().await;
            s.login().await
        }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert_eq!(v.error, None);
    assert!(r.secure.value(KEY_PENDING_LOGIN).is_none());
}

#[test]
fn pending_blocked_and_offline_states() {
    let r = rig(|idp| Arc::new(browser(idp)));
    r.backend.with(|s| s.me.access = pb::Access::Pending as i32);
    let v = block_on({
        let s = r.session.clone();
        async move {
            s.restore().await;
            s.login().await
        }
    });
    assert!(matches!(v.state, SessionState::Pending { .. }), "{v:?}");
    // Approved later: refresh() sees it.
    r.backend
        .with(|s| s.me.access = pb::Access::Approved as i32);
    let v = block_on({
        let s = r.session.clone();
        async move { s.refresh().await }
    });
    assert!(v.state.is_signed_in());
    // Any call telling BLOCKED moves the state.
    block_on({
        let s = r.session.clone();
        async move {
            s.handle_error(&crate::testing::err(
                tonic::Code::PermissionDenied,
                pb::Reason::Blocked,
                "Доступ закрыт",
            ))
            .await
        }
    });
    assert!(matches!(r.session.state(), SessionState::Blocked { .. }));
    // Offline at start with tokens: the cached account, offline.
    r.backend.fail_next(
        "GetAuthConfig",
        crate::testing::err(
            tonic::Code::Unavailable,
            pb::Reason::Unspecified,
            "Нет связи",
        ),
    );
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert!(v.offline);
    let SessionState::SignedIn { me } = v.state else {
        panic!("{:?}", v.state)
    };
    assert_eq!(me.user_id, 42);
    // GetMe UNAUTHENTICATED (after the Api's own retry) signs out and forgets the tokens.
    r.backend.fail_next(
        "GetMe",
        crate::testing::err(
            tonic::Code::Unauthenticated,
            pb::Reason::Unspecified,
            "нужно войти",
        ),
    );
    let v = block_on({
        let s = r.session.clone();
        async move { s.refresh().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(r.secure.value(KEY_TOKENS).is_none());
}

/// A signed-in rig whose account is the app-only user −5 of login `kc-sub-1`, with automatic import, Health and a
/// picked photo waiting in the queue.
fn signed_in_with_state() -> (Rig, std::path::PathBuf) {
    let r = rig(|idp| Arc::new(browser(idp)));
    r.backend.with(|s| {
        s.me.user_id = -5;
        s.me.sub = "kc-sub-1".into();
    });
    block_on({
        let s = r.session.clone();
        async move {
            s.restore().await;
            s.login().await;
        }
    });
    assert!(r.session.state().is_signed_in());
    let picked = r.store.dir().join("picked.jpg");
    std::fs::write(&picked, b"jpeg").unwrap();
    r.store
        .update::<Settings, _>(|v| {
            v.auto_import.enabled = true;
            v.health = crate::storage::HealthSettings::all();
        })
        .unwrap();
    r.store
        .update::<crate::storage::PhotoQueue, _>(|q| {
            q.manual.push(crate::storage::ManualJob {
                client_group_id: "g-1".into(),
                items: vec![crate::storage::ManualItem {
                    path: picked.clone(),
                    ..Default::default()
                }],
                ..Default::default()
            })
        })
        .unwrap();
    r.store
        .save(&crate::storage::HealthSyncState {
            after_seq: 77,
            feed_user_id: -5,
            ..Default::default()
        })
        .unwrap();
    (r, picked)
}

#[test]
fn another_person_wipes_the_previous_ones_state() {
    let (r, picked) = signed_in_with_state();
    // Someone else signs in on this phone (another Keycloak login).
    r.backend.with(|s| {
        s.me.user_id = -6;
        s.me.sub = "kc-sub-2".into();
    });
    block_on({
        let s = r.session.clone();
        async move { s.refresh().await }
    });
    assert_eq!(
        r.store.load::<crate::storage::HealthSyncState>().after_seq,
        0
    );
    let settings = r.store.load::<Settings>();
    assert!(!settings.auto_import.enabled && !settings.health.any());
    assert!(
        r.store
            .load::<crate::storage::PhotoQueue>()
            .manual
            .is_empty()
    );
    assert!(!picked.exists());
    assert_eq!(r.store.load::<CachedMe>().me().unwrap().user_id, -6);
}

#[test]
fn linking_telegram_keeps_the_device_state() {
    let (r, picked) = signed_in_with_state();
    // LinkTelegram merged the app account into Telegram user 123456789: the same login, a new user id.
    let linked = pb::Me {
        user_id: 123_456_789,
        sub: "kc-sub-1".into(),
        access: pb::Access::Approved as i32,
        timezone: "Europe/Berlin".into(),
        telegram_linked: true,
        ..Default::default()
    };
    r.backend.with(|s| s.me = linked.clone());
    let v = block_on({
        let s = r.session.clone();
        async move { s.adopt_me(linked).await }
    });
    assert!(v.state.is_signed_in());
    let settings = r.store.load::<Settings>();
    assert!(settings.auto_import.enabled, "auto-import stays on");
    assert!(settings.health.write_meals, "Health stays on");
    let q = r.store.load::<crate::storage::PhotoQueue>();
    assert_eq!(q.manual.len(), 1, "the picked photo still goes out");
    assert!(picked.exists());
    // The Health cursor is left for the sync, which restarts it for the new diary (health tests).
    assert_eq!(
        r.store.load::<crate::storage::HealthSyncState>().after_seq,
        77
    );
    assert_eq!(
        r.store.load::<CachedMe>().me().unwrap().user_id,
        123_456_789
    );
    // A later GetMe says the same: still nothing wiped.
    block_on({
        let s = r.session.clone();
        async move { s.refresh().await }
    });
    assert!(r.store.load::<Settings>().auto_import.enabled);
}

#[test]
fn account_changes_are_decided_by_the_login() {
    let me = |user_id: i64, sub: &str| pb::Me {
        user_id,
        sub: sub.into(),
        ..Default::default()
    };
    use AccountChange::*;
    assert_eq!(account_change(&me(-5, "a"), &me(-5, "a")), Same);
    assert_eq!(account_change(&me(-5, "a"), &me(42, "a")), Linked);
    assert_eq!(account_change(&me(-5, "a"), &me(-5, "b")), Other);
    assert_eq!(account_change(&me(-5, "a"), &me(-6, "b")), Other);
    // The dev server (HZ_AUTH=off) and old caches without a sub: by user id.
    assert_eq!(account_change(&me(-1, ""), &me(-1, "dev:-1")), Same);
    assert_eq!(account_change(&me(-1, ""), &me(-2, "")), Other);
    // A Me without a user id says nothing.
    assert_eq!(account_change(&me(0, ""), &me(-2, "x")), Same);
    assert_eq!(account_change(&me(-2, "x"), &me(0, "")), Same);
}

#[test]
fn a_transient_refresh_failure_never_signs_out() {
    let (r, _picked) = signed_in_with_state();
    // A proxy in front of Keycloak answers 429 with an HTML page; the access token has expired.
    r.idp
        .with(|s| s.refresh_garbage = Some("429 Too Many Requests"));
    let api = Api::new(
        "http://127.0.0.1:9",
        "1.0",
        Some(r.session.tokens().clone()),
    )
    .unwrap();
    let weak = r.session.downgrade();
    api.set_on_auth_lost(move || {
        if let Some(s) = weak.upgrade() {
            s.auth_lost();
        }
    });
    let err = block_on({
        let (ts, api) = (r.session.tokens().clone(), api.clone());
        async move {
            let mut t = ts.snapshot().await.unwrap();
            t.expires_at = 0;
            ts.set(t).await.unwrap();
            api.fresh_clients().await.map(|_| ())
        }
    })
    .unwrap_err();
    assert!(!err.is_unauthenticated(), "{err:?}");
    assert!(err.is_offline(), "{err:?}");
    // The UI passes every RPC error to the session: it stays signed in, the tokens stay.
    block_on({
        let s = r.session.clone();
        async move { s.handle_error(&err).await }
    });
    assert!(r.session.state().is_signed_in());
    assert!(r.secure.value(KEY_TOKENS).is_some());
    assert!(r.session.tokens().has_tokens());
    // Keycloak is back: the same refresh token works.
    r.idp.with(|s| s.refresh_garbage = None);
    block_on({
        let api = api.clone();
        async move { api.fresh_clients().await.map(|_| ()) }
    })
    .unwrap();
}

#[test]
fn dev_server_without_login() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new(); // auth disabled
    let secure = Arc::new(MemorySecureStore::new());
    let mut parts = fake::parts(dir.path(), "http://127.0.0.1:1");
    parts.platform.secure = secure.clone();
    let http = Http::new().unwrap();
    let session = Session::new(
        parts.platform.clone(),
        info(),
        Store::open(dir.path()).unwrap(),
        Arc::new(backend.clone()),
        TokenSource::new(http.clone(), secure),
        http,
    );
    let v = block_on({
        let s = session.clone();
        async move { s.restore().await }
    });
    assert!(!v.auth_enabled);
    assert!(v.state.is_signed_in());
    // The server's minimum revision above ours → update required.
    backend.with(|s| s.server_info.min_app_revision = crate::API_REVISION + 1);
    let v = block_on({
        let s = session.clone();
        async move { s.restore().await }
    });
    assert!(v.update_required);
}

// ---------------------------------------------------------------------------------------------------------------
// A server in local mode: invites and device sessions (ADR-0002 O3)
// ---------------------------------------------------------------------------------------------------------------

const INVITE: &str = "K7QM-3XPV-9DNA";

fn local_me() -> pb::Me {
    pb::Me {
        user_id: -7,
        sub: "local:7".into(),
        display_name: "Мама".into(),
        access: pb::Access::Approved as i32,
        timezone: "Europe/Berlin".into(),
        ..Default::default()
    }
}

/// A rig whose server signs in by invites only (no browser, no IdP).
fn local_rig() -> Rig {
    let r = rig(|_| {
        Arc::new(ScriptedAuthBrowser::new(crate::MOBILE_REDIRECT_URI, |_| {
            panic!("a local server never opens a browser")
        }))
    });
    r.backend.local_mode(INVITE, local_me());
    r
}

fn redeem(r: &Rig, code: &str, name: &str) -> Result<SessionView, ApiError> {
    let (s, code, name) = (r.session.clone(), code.to_string(), name.to_string());
    block_on(async move { s.redeem_invite(&code, &name).await })
}

fn stored(r: &Rig) -> Option<Tokens> {
    r.secure
        .value(KEY_TOKENS)
        .map(|j| serde_json::from_str(&j).unwrap())
}

#[test]
fn an_invite_signs_in_and_the_session_token_is_the_bearer() {
    let r = local_rig();
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert_eq!(v.auth_mode, AuthMode::Local);
    assert!(v.error.is_none());
    // «Войти» of an OIDC server is no way in here: it says how instead of opening a browser.
    let v = block_on({
        let s = r.session.clone();
        async move { s.login().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(v.error.unwrap().contains("по приглашению"));

    // Typed loosely, with a name.
    let v = redeem(&r, " k7qm 3xpv 9dna ", " Саша ").unwrap();
    let SessionState::SignedIn { me } = &v.state else {
        panic!("{v:?}")
    };
    assert_eq!(me.user_id, -7);
    assert_eq!(me.display_name, "Саша");
    let req = r.backend.with(|s| s.redeems[0].clone());
    assert_eq!(req.code, INVITE);
    assert_eq!(req.display_name, "Саша");
    assert_eq!(req.installation_id, "inst-1");
    assert_eq!(req.platform, pb::Platform::Ios as i32);
    assert_eq!(req.device_name, "iPhone");
    // The session token is kept like the OIDC tokens, as one `tokens` record of its own kind.
    let t = stored(&r).unwrap();
    assert_eq!((t.kind, t.access.as_str()), (TokenKind::Session, "hzs_1"));
    assert!(t.refresh.is_empty());
    assert_eq!(r.store.load::<CachedMe>().me().unwrap().user_id, -7);
    assert_eq!(r.backend.with(|s| s.devices.len()), 1, "RegisterDevice");

    // The Bearer of every call, as it is (never refreshed).
    let api = Api::new(
        "http://127.0.0.1:9",
        "1.0",
        Some(r.session.tokens().clone()),
    )
    .unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = block_on({
        let (api, seen) = (api.clone(), seen.clone());
        async move {
            api.unary(pb::GetMeRequest {}, move |c, _r| {
                seen.lock().unwrap().push(c.bearer_value());
                async move {
                    Ok(tonic::Response::new(pb::GetMeResponse {
                        me: Some(local_me()),
                    }))
                }
            })
            .await
        }
    })
    .unwrap();
    assert_eq!(out.me.unwrap().user_id, -7);
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![Some("Bearer hzs_1".to_string())]
    );
    // A restart restores the session with it.
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert!(v.state.is_signed_in(), "{v:?}");
}

#[test]
fn a_closed_session_signs_out_without_any_refresh() {
    let r = local_rig();
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    redeem(&r, INVITE, "").unwrap();
    let api = Api::new(
        "http://127.0.0.1:9",
        "1.0",
        Some(r.session.tokens().clone()),
    )
    .unwrap();
    let weak = r.session.downgrade();
    api.set_on_auth_lost(move || {
        if let Some(s) = weak.upgrade() {
            s.auth_lost();
        }
    });
    // The administrator revoked the device: the server answers UNAUTHENTICATED.
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let err = block_on({
        let (api, calls) = (api.clone(), calls.clone());
        async move {
            api.unary(pb::GetMeRequest {}, move |_c, _r| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    Err::<tonic::Response<pb::GetMeResponse>, _>(tonic::Status::unauthenticated(
                        "сессия отозвана",
                    ))
                }
            })
            .await
        }
    })
    .unwrap_err();
    assert!(err.is_unauthenticated(), "{err:?}");
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "no retry"
    );
    assert_eq!(r.idp.grants("refresh_token"), 0, "nothing to refresh");
    assert_eq!(r.session.state(), SessionState::SignedOut);
    assert!(
        r.session.view().error.unwrap().contains("код нового входа"),
        "{:?}",
        r.session.view()
    );
    assert!(stored(&r).is_none());
    assert!(!r.session.tokens().has_tokens());
}

#[test]
fn signing_out_closes_the_device_session_first() {
    let r = local_rig();
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    redeem(&r, INVITE, "").unwrap();
    r.store
        .update::<Settings, _>(|v| v.auto_import.enabled = true)
        .unwrap();
    let v = block_on({
        let s = r.session.clone();
        async move { s.logout().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert_eq!(r.backend.with(|s| s.sign_outs), 1);
    let calls = r.backend.calls();
    let sign_out = calls.iter().rposition(|c| c == "SignOut").unwrap();
    assert!(sign_out > calls.iter().rposition(|c| c == "GetMe").unwrap_or(0));
    assert!(stored(&r).is_none());
    assert!(!r.store.load::<Settings>().auto_import.enabled);
    assert!(r.idp.with(|s| s.revoked.is_empty()), "no OIDC revocation");
    // Offline: the sign-out goes on locally.
    redeem_again_after_new_invite(&r);
    r.backend.fail_next(
        "SignOut",
        crate::testing::err(tonic::Code::Unavailable, pb::Reason::Unspecified, "offline"),
    );
    let v = block_on({
        let s = r.session.clone();
        async move { s.logout().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(stored(&r).is_none());
}

fn redeem_again_after_new_invite(r: &Rig) {
    r.backend.local_mode("AAAA-BBBB-CCCC", local_me());
    redeem(r, "AAAA-BBBB-CCCC", "").unwrap();
    assert!(stored(r).is_some());
}

#[test]
fn a_used_or_wrong_invite_keeps_the_person_out() {
    let r = local_rig();
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    let e = redeem(&r, "ZZZZ-ZZZZ-ZZZZ", "").unwrap_err();
    assert!(e.has_reason(pb::Reason::LinkCodeInvalid), "{e:?}");
    assert_eq!(r.session.state(), SessionState::SignedOut);
    assert!(stored(&r).is_none());
    redeem(&r, INVITE, "").unwrap();
    block_on({
        let s = r.session.clone();
        async move { s.logout().await }
    });
    // One-time: the same code again.
    let e = redeem(&r, INVITE, "").unwrap_err();
    assert!(e.has_reason(pb::Reason::LinkCodeInvalid));
    // A network failure is the network's.
    r.backend.fail_next(
        "RedeemInvite",
        crate::testing::err(tonic::Code::Unavailable, pb::Reason::Unspecified, "offline"),
    );
    assert!(redeem(&r, INVITE, "").unwrap_err().is_offline());
}

#[test]
fn an_invite_on_an_oidc_server_is_refused_before_any_call() {
    let r = rig(|idp| Arc::new(browser(idp)));
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    let e = redeem(&r, INVITE, "").unwrap_err();
    assert_eq!(e.code, tonic::Code::FailedPrecondition);
    assert!(!r.backend.calls().contains(&"RedeemInvite".to_string()));
}

#[test]
fn a_login_of_the_other_kind_is_dropped_at_restore() {
    // OIDC tokens on a server that now signs in by invites.
    let r = local_rig();
    block_on({
        let ts = r.session.tokens().clone();
        async move {
            ts.set(Tokens {
                access: "at-old".into(),
                refresh: "rt-old".into(),
                expires_at: now_s() + 600,
                ..Default::default()
            })
            .await
            .unwrap()
        }
    });
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(stored(&r).is_none());
    assert!(!r.backend.calls().contains(&"GetMe".to_string()));
    // And a device session on an OIDC server.
    let r = rig(|idp| Arc::new(browser(idp)));
    block_on({
        let ts = r.session.tokens().clone();
        async move {
            ts.set(Tokens {
                kind: TokenKind::Session,
                access: "hzs_9".into(),
                ..Default::default()
            })
            .await
            .unwrap()
        }
    });
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(stored(&r).is_none());
}

#[test]
fn tokens_of_older_versions_read_as_oidc() {
    let t: Tokens = serde_json::from_str(r#"{"access":"a","refresh":"r","expires_at":5}"#).unwrap();
    assert_eq!(t.kind, TokenKind::Oidc);
    let s: Tokens = serde_json::from_str(r#"{"kind":"session","access":"hzs_1"}"#).unwrap();
    assert_eq!(s.kind, TokenKind::Session);
    assert!(
        !format!("{s:?}").contains("hzs_1"),
        "Debug never prints secrets"
    );
}

#[test]
fn offline_at_start_the_mode_and_the_server_info_come_from_the_last_visit() {
    let r = local_rig();
    r.backend
        .with(|s| s.server_info.instance_name = "Семейный дневник".into());
    block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    r.backend.fail_next(
        "GetAuthConfig",
        crate::testing::err(
            tonic::Code::Unavailable,
            pb::Reason::Unspecified,
            "Нет связи",
        ),
    );
    r.backend.fail_next(
        "GetServerInfo",
        crate::testing::err(
            tonic::Code::Unavailable,
            pb::Reason::Unspecified,
            "Нет связи",
        ),
    );
    let v = block_on({
        let s = r.session.clone();
        async move { s.restore().await }
    });
    assert!(v.offline);
    assert_eq!(v.state, SessionState::SignedOut);
    assert_eq!(v.auth_mode, AuthMode::Local);
    assert_eq!(v.server, "https://fake.test");
    assert_eq!(
        v.server_info.map(|i| i.instance_name),
        Some("Семейный дневник".into())
    );
}

// ---------------------------------------------------------------------------------------------------------------
// The login is as safe as the server's address, and is used only where it was made
// ---------------------------------------------------------------------------------------------------------------

fn login(r: &Rig) -> SessionView {
    let s = r.session.clone();
    block_on(async move { s.login().await })
}

fn restore(r: &Rig) -> SessionView {
    let s = r.session.clone();
    block_on(async move { s.restore().await })
}

#[test]
fn the_provider_must_name_itself_and_keep_to_https() {
    let r = rig(|idp| Arc::new(browser(idp)));
    restore(&r);
    let issuer = r.idp.issuer.clone();
    // A discovery document of another issuer: whoever answers there is not this server's provider.
    r.idp.with(|s| {
        s.discovery = Some(format!(
            r#"{{"issuer":"https://evil.example/realms/t","authorization_endpoint":"{issuer}/auth","token_endpoint":"{issuer}/token"}}"#
        ))
    });
    let v = login(&r);
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(
        v.error.as_deref().unwrap_or("").contains("назвался"),
        "{v:?}"
    );
    // Its endpoints over plain HTTP to the internet: the code and the tokens would cross it in the clear.
    r.idp.with(|s| {
        s.discovery = Some(format!(
            r#"{{"issuer":"{issuer}","authorization_endpoint":"{issuer}/auth","token_endpoint":"http://tokens.example.org/token"}}"#
        ))
    });
    let v = login(&r);
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(
        v.error.as_deref().unwrap_or("").contains("без шифрования"),
        "{v:?}"
    );
    r.idp.with(|s| {
        s.discovery = Some(format!(
            r#"{{"issuer":"{issuer}","authorization_endpoint":"http://login.example.org/auth","token_endpoint":"{issuer}/token"}}"#
        ))
    });
    assert!(
        login(&r)
            .error
            .unwrap_or_default()
            .contains("без шифрования")
    );
    assert_eq!(
        r.idp.grants("authorization_code"),
        0,
        "no code was ever sent"
    );
    // An issuer over plain HTTP to the internet is not even asked.
    let asked = r.idp.with(|s| s.requests.len());
    r.backend
        .with(|s| s.auth.issuer = "http://id.example.org/realms/t".into());
    restore(&r);
    assert!(
        login(&r)
            .error
            .unwrap_or_default()
            .contains("без шифрования")
    );
    assert_eq!(r.idp.with(|s| s.requests.len()), asked);
    // One trailing slash apart is the same issuer (as the server compares them); on the home network plain HTTP
    // is allowed (the mock provider is on 127.0.0.1).
    r.idp.with(|s| s.discovery = None);
    r.backend.with(|s| s.auth.issuer = format!("{issuer}/"));
    restore(&r);
    let v = login(&r);
    assert!(v.state.is_signed_in(), "{v:?}");
    assert!(same_issuer(
        "https://a.example/realms/x/",
        "https://a.example/realms/x"
    ));
    assert!(!same_issuer("", ""));
    assert!(!same_issuer(
        "https://a.example/realms/x",
        "https://a.example/realms/y"
    ));
}

#[test]
fn a_login_of_another_provider_or_server_is_never_sent() {
    // OIDC tokens made with another provider (the operator moved to another one).
    let r = rig(|idp| Arc::new(browser(idp)));
    let other = Tokens {
        access: "at-x".into(),
        refresh: "rt-x".into(),
        expires_at: now_s() + 600,
        issuer: "https://old-id.example.org/realms/x".into(),
        client_id: "hvatit".into(),
        token_endpoint: "https://old-id.example.org/realms/x/token".into(),
        revocation_endpoint: "https://old-id.example.org/realms/x/revoke".into(),
        obtained_at: now_s(),
        ..Default::default()
    };
    block_on({
        let (ts, t) = (r.session.tokens().clone(), other.clone());
        async move { ts.set(t).await.unwrap() }
    });
    let v = restore(&r);
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(stored(&r).is_none());
    assert!(
        !r.backend.calls().contains(&"GetMe".to_string()),
        "never sent"
    );
    // Made with this server's provider (one trailing slash apart): kept.
    let ours = Tokens {
        issuer: format!("{}/", r.idp.issuer),
        token_endpoint: format!("{}/token", r.idp.issuer),
        ..other
    };
    block_on({
        let ts = r.session.tokens().clone();
        async move { ts.set(ours).await.unwrap() }
    });
    assert!(restore(&r).state.is_signed_in());
    // A device session of another server (an address that changed hands).
    let r = local_rig();
    block_on({
        let ts = r.session.tokens().clone();
        async move {
            ts.set(Tokens {
                kind: TokenKind::Session,
                access: "hzs_old".into(),
                issuer: "https://other.example".into(),
                ..Default::default()
            })
            .await
            .unwrap()
        }
    });
    let v = restore(&r);
    assert_eq!(v.state, SessionState::SignedOut);
    assert!(stored(&r).is_none());
    assert!(!r.backend.calls().contains(&"GetMe".to_string()));
}

#[test]
fn a_refused_session_never_deletes_a_newer_login() {
    let secure: Arc<dyn SecureStore> = Arc::new(MemorySecureStore::new());
    let http = Http::new().unwrap();
    let session = |access: &str| Tokens {
        kind: TokenKind::Session,
        access: access.into(),
        ..Default::default()
    };
    let read = {
        let secure = secure.clone();
        move || {
            block_on({
                let secure = secure.clone();
                async move { secure.get(KEY_TOKENS.into()).await.unwrap() }
            })
            .map(|j| serde_json::from_str::<Tokens>(&j).unwrap().access)
        }
    };
    let (ui, bg, bg2) = (
        TokenSource::new(http.clone(), secure.clone()),
        TokenSource::new(http.clone(), secure.clone()),
        TokenSource::new(http, secure.clone()),
    );
    block_on({
        let (ui, bg, bg2) = (ui.clone(), bg.clone(), bg2.clone());
        let (old, new) = (session("hzs_old"), session("hzs_new"));
        async move {
            // Two background runs hold the old session; the UI signs in with a new invite meanwhile.
            ui.set(old).await.unwrap();
            assert!(bg.load().await.unwrap());
            assert!(bg2.load().await.unwrap());
            ui.set(new).await.unwrap();
            // The server refuses the old one: the newer login is adopted, not deleted…
            assert_eq!(
                bg.force_refresh().await.unwrap().as_deref(),
                Some("hzs_new")
            );
            // …and GetMe's UNAUTHENTICATED (`forget_refused`) forgets only the old one.
            bg2.forget_refused().await.unwrap();
            assert!(!bg2.has_tokens());
        }
    });
    assert_eq!(read().as_deref(), Some("hzs_new"));
    // The refused login itself is deleted.
    block_on({
        let ui = ui.clone();
        async move {
            assert_eq!(
                ui.force_refresh().await.unwrap_err(),
                AuthError::SessionClosed
            );
        }
    });
    assert_eq!(read(), None);
}

#[test]
fn an_invite_is_redeemed_only_while_nobody_is_signed_in() {
    let r = local_rig();
    restore(&r);
    redeem(&r, INVITE, "").unwrap();
    let other = pb::Me {
        user_id: -8,
        sub: "local:8".into(),
        ..local_me()
    };
    r.backend.local_mode("AAAA-BBBB-CCCC", other);
    let e = redeem(&r, "AAAA-BBBB-CCCC", "").unwrap_err();
    assert_eq!(e.code, tonic::Code::FailedPrecondition);
    assert!(e.message.contains("сначала выйди"), "{e:?}");
    assert_eq!(r.backend.with(|s| s.redeems.len()), 1, "never sent");
    assert_eq!(stored(&r).unwrap().access, "hzs_1");
    assert_eq!(r.store.load::<CachedMe>().me().unwrap().user_id, -7);
    // Signed out, it goes through.
    block_on({
        let s = r.session.clone();
        async move { s.logout().await }
    });
    let v = redeem(&r, "AAAA-BBBB-CCCC", "").unwrap();
    assert_eq!(v.state.me().unwrap().user_id, -8);
}

#[test]
fn errors_of_the_login_name_no_provider() {
    // Any OpenID Connect provider (Keycloak, Authentik, Zitadel…): the login screen says «сервис входа».
    let r = rig(|idp| Arc::new(browser(idp)));
    r.backend
        .with(|s| s.auth.issuer = s.auth.issuer.replace("/realms/t", "/realms/gone"));
    restore(&r);
    let v = login(&r);
    let e = v.error.unwrap_or_default();
    assert!(e.contains("ервис входа ответил 404"), "{e}");
    assert!(!e.contains("Keycloak"), "{e}");
    assert!(
        AuthError::SessionClosed
            .to_string()
            .contains("код нового входа")
    );
}
