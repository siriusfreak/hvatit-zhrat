//! Test doubles shared by the unit tests: a mock Keycloak over HTTP and an in-memory backend that behaves like
//! a small server (idempotent uploads and groups, drafts, a change feed).
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tonic::Code;

use crate::{
    api::{ApiError, ApiFuture, Backend},
    auth::pkce_challenge,
    pb,
};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the mock IdP does and saw.
#[derive(Default, Debug)]
pub struct IdpState {
    /// (path, form) of every request.
    pub requests: Vec<(String, HashMap<String, String>)>,
    /// The code the "browser" got; the token endpoint accepts only it.
    pub code: String,
    /// The code challenge the "browser" saw in the authorization URL.
    pub challenge: Option<String>,
    pub expires_in: u64,
    /// Return a new refresh token on every refresh (and invalidate the old one).
    pub rotate: bool,
    /// Refuse every refresh with invalid_grant.
    pub reject_refresh: bool,
    /// Answer every refresh with this status and a body that is not OAuth JSON (a proxy's 403/429, a captive
    /// portal's page).
    pub refresh_garbage: Option<&'static str>,
    pub valid_refresh: Vec<String>,
    pub issued: u32,
    pub revoked: Vec<String>,
    /// The discovery document as given (another issuer, endpoints elsewhere); None: the provider's own.
    pub discovery: Option<String>,
}

pub struct MockIdp {
    pub issuer: String,
    state: Arc<Mutex<IdpState>>,
    stop: Arc<AtomicBool>,
}

impl MockIdp {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let issuer = format!("http://127.0.0.1:{port}/realms/t");
        let state = Arc::new(Mutex::new(IdpState {
            code: "the-code".into(),
            expires_in: 300,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp, iss) = (state.clone(), stop.clone(), issuer.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        // Generous: on a loaded machine a client's request can arrive seconds late.
                        stream
                            .set_read_timeout(Some(Duration::from_secs(30)))
                            .unwrap();
                        handle(stream, &st, &iss);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            issuer,
            state,
            stop,
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut IdpState) -> R) -> R {
        f(&mut lock(&self.state))
    }

    pub fn state(&self) -> Arc<Mutex<IdpState>> {
        self.state.clone()
    }

    /// Token endpoint requests with this grant type.
    pub fn grants(&self, grant: &str) -> usize {
        self.with(|s| {
            s.requests
                .iter()
                .filter(|(p, f)| {
                    p.ends_with("/token") && f.get("grant_type").map(String::as_str) == Some(grant)
                })
                .count()
        })
    }
}

impl Drop for MockIdp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn parse_form(body: &str) -> HashMap<String, String> {
    body.split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (crate::auth::dec(k), crate::auth::dec(v)))
        .collect()
}

fn handle(stream: std::net::TcpStream, state: &Mutex<IdpState>, issuer: &str) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; len];
    let _ = reader.read_exact(&mut body);
    let form = parse_form(&String::from_utf8_lossy(&body));
    let path_only = path.split('?').next().unwrap_or("").to_string();
    let (status, json) = respond(&path_only, &form, state, issuer);
    lock(state).requests.push((path_only, form));
    let mut stream = stream;
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
}

fn respond(
    path: &str,
    form: &HashMap<String, String>,
    state: &Mutex<IdpState>,
    issuer: &str,
) -> (&'static str, String) {
    let prefix = issuer
        .split_once("/realms")
        .map(|(_, p)| format!("/realms{p}"))
        .unwrap_or_default();
    let rel = path.strip_prefix(&prefix).unwrap_or(path);
    let mut s = lock(state);
    let bad = |e: &str| {
        (
            "400 Bad Request",
            format!(r#"{{"error":"{e}","error_description":"mock"}}"#),
        )
    };
    match rel {
        "/.well-known/openid-configuration" => (
            "200 OK",
            s.discovery.clone().unwrap_or_else(|| {
                format!(
                    r#"{{"issuer":"{issuer}","authorization_endpoint":"{issuer}/auth","token_endpoint":"{issuer}/token","revocation_endpoint":"{issuer}/revoke"}}"#
                )
            }),
        ),
        "/token" => {
            let grant = form.get("grant_type").map(String::as_str).unwrap_or("");
            if form.get("client_id").map(String::as_str) != Some("hvatit") {
                return bad("invalid_client");
            }
            let refresh_out = match grant {
                "authorization_code" => {
                    if form.get("code") != Some(&s.code)
                        || form.get("redirect_uri").is_none_or(|r| r.is_empty())
                    {
                        return bad("invalid_grant");
                    }
                    if let Some(ch) = &s.challenge
                        && form.get("code_verifier").map(|v| pkce_challenge(v)) != Some(ch.clone())
                    {
                        return bad("invalid_grant");
                    }
                    s.issued += 1;
                    let rt = format!("rt-{}", s.issued);
                    s.valid_refresh.push(rt.clone());
                    Some(rt)
                }
                "refresh_token" => {
                    if let Some(status) = s.refresh_garbage {
                        return (status, "<html>Too many requests</html>".into());
                    }
                    let given = form.get("refresh_token").cloned().unwrap_or_default();
                    if s.reject_refresh || !s.valid_refresh.contains(&given) {
                        return bad("invalid_grant");
                    }
                    s.issued += 1;
                    if s.rotate {
                        s.valid_refresh.retain(|r| r != &given);
                        let rt = format!("rt-{}", s.issued);
                        s.valid_refresh.push(rt.clone());
                        Some(rt)
                    } else {
                        None
                    }
                }
                _ => return bad("unsupported_grant_type"),
            };
            let refresh = refresh_out
                .map(|r| format!(r#","refresh_token":"{r}""#))
                .unwrap_or_default();
            (
                "200 OK",
                format!(
                    r#"{{"access_token":"at-{}","expires_in":{}{refresh},"token_type":"Bearer"}}"#,
                    s.issued, s.expires_in
                ),
            )
        }
        "/revoke" => {
            if let Some(t) = form.get("token") {
                s.revoked.push(t.clone());
                s.valid_refresh.retain(|r| r != t);
            }
            ("200 OK", "{}".into())
        }
        _ => ("404 Not Found", "{}".into()),
    }
}

/// An invite of the in-memory server (local mode): the account it opens.
#[derive(Clone, Debug, Default)]
pub struct FakeInvite {
    pub me: pb::Me,
    /// Already redeemed.
    pub used: bool,
}

/// The in-memory server.
#[derive(Default)]
pub struct ServerState {
    /// The URL the backend points at (`Backend::server`).
    pub server: String,
    /// Every `set_server` the core made.
    pub servers: Vec<String>,
    pub calls: Vec<String>,
    pub auth: pb::GetAuthConfigResponse,
    pub server_info: pb::GetServerInfoResponse,
    pub me: pb::Me,
    /// Errors returned instead of answering, by method name, in order.
    pub fail: HashMap<&'static str, VecDeque<ApiError>>,
    /// Methods that never answer (a server that accepted the connection and went silent).
    pub hang: HashSet<&'static str>,
    /// Methods that answer only after this long (a slow upload).
    pub delay: HashMap<&'static str, std::time::Duration>,
    /// client_photo_id → stored photo.
    pub uploads: BTreeMap<String, pb::Photo>,
    pub upload_requests: Vec<pb::UploadPhotoRequest>,
    pub drafts: BTreeMap<i64, pb::Draft>,
    pub next_draft: i64,
    pub submits: Vec<pb::SubmitPhotoGroupRequest>,
    pub adds: Vec<pb::AddPhotosToDraftRequest>,
    pub confirms: Vec<pb::ConfirmDraftsRequest>,
    pub day: pb::GetDayResponse,
    /// Pages of ListChanges, served in order (then an empty page at the last next_seq).
    pub changes: VecDeque<pb::ListChangesResponse>,
    pub change_requests: Vec<pb::ListChangesRequest>,
    pub weights: Vec<pb::ReportWeightsRequest>,
    pub workouts: Vec<pb::ImportWorkoutsRequest>,
    pub daily: Vec<pb::ReportDailyActivityRequest>,
    pub update_me: Vec<pb::UpdateMeRequest>,
    pub devices: Vec<pb::RegisterDeviceRequest>,
    pub deleted_account: bool,
    /// Normalised invite code → what it opens (local mode).
    pub invites: HashMap<String, FakeInvite>,
    pub redeems: Vec<pb::RedeemInviteRequest>,
    /// Device session tokens handed out and still valid.
    pub sessions: Vec<String>,
    /// SignOut calls.
    pub sign_outs: u32,
    /// client_group_id of a group that joined another draft (`join_nearby`) → that draft.
    pub aliases: HashMap<String, i64>,
}

/// The capture times of a draft's photos, as an interval (ms).
fn photo_span(photos: &[pb::Photo]) -> Option<(i64, i64)> {
    let times: Vec<i64> = photos
        .iter()
        .filter_map(|p| p.taken_at.as_ref().map(crate::time::from_proto))
        .collect();
    Some((*times.iter().min()?, *times.iter().max()?))
}

#[derive(Clone, Default)]
pub struct FakeBackend {
    pub state: Arc<Mutex<ServerState>>,
}

fn open(status: i32) -> bool {
    use pb::DraftStatus as S;
    matches!(
        S::try_from(status).unwrap_or(S::Unspecified),
        S::Queued | S::Processing | S::Ready | S::NeedsAnswer | S::Failed | S::Receipt | S::NotFood
    )
}

impl FakeBackend {
    pub fn new() -> Self {
        let b = Self::default();
        b.with(|s| {
            s.auth = pb::GetAuthConfigResponse {
                enabled: false,
                ..Default::default()
            };
            s.me = pb::Me {
                user_id: -1,
                access: pb::Access::Approved as i32,
                timezone: "Europe/Berlin".into(),
                ai_consent: true,
                ..Default::default()
            };
            s.next_draft = 100;
            s.server = "https://fake.test".into();
        });
        b
    }

    /// A server in local mode that knows the invite `code` for the account `me`.
    pub fn local_mode(&self, code: &str, me: pb::Me) {
        self.with(|s| {
            s.auth = pb::GetAuthConfigResponse {
                enabled: true,
                mode: pb::AuthMode::Local as i32,
                ..Default::default()
            };
            s.server_info.auth_mode = pb::AuthMode::Local as i32;
            s.invites.insert(
                crate::server::normalize_invite(code),
                FakeInvite { me, used: false },
            );
        });
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut ServerState) -> R) -> R {
        f(&mut lock(&self.state))
    }

    pub fn fail_next(&self, method: &'static str, e: ApiError) {
        self.with(|s| s.fail.entry(method).or_default().push_back(e));
    }

    pub fn calls(&self) -> Vec<String> {
        self.with(|s| s.calls.clone())
    }

    /// Sets a draft's status as the server's worker would.
    pub fn set_draft(&self, id: i64, f: impl FnOnce(&mut pb::Draft)) {
        self.with(|s| {
            if let Some(d) = s.drafts.get_mut(&id) {
                f(d);
                d.version += 1;
            }
        });
    }

    fn answer<T: Send + 'static>(
        &self,
        method: &'static str,
        f: impl FnOnce(&mut ServerState) -> Result<T, ApiError>,
    ) -> ApiFuture<T> {
        let (res, delay) = self.with(|s| {
            s.calls.push(method.to_string());
            let delay = s.delay.get(method).copied();
            if s.hang.contains(method) {
                return (None, delay);
            }
            if let Some(e) = s.fail.get_mut(method).and_then(|q| q.pop_front()) {
                return (Some(Err(e)), delay);
            }
            (Some(f(s)), delay)
        });
        match (res, delay) {
            (None, _) => Box::pin(futures::future::pending()),
            (Some(res), None) => Box::pin(futures::future::ready(res)),
            (Some(res), Some(d)) => Box::pin(async move {
                tokio::time::sleep(d).await;
                res
            }),
        }
    }

    /// `method` stops answering (or answers again).
    pub fn set_hang(&self, method: &'static str, hang: bool) {
        self.with(|s| {
            if hang {
                s.hang.insert(method);
            } else {
                s.hang.remove(method);
            }
        });
    }
}

pub fn err(code: Code, reason: pb::Reason, msg: &str) -> ApiError {
    ApiError {
        code,
        reason,
        message: msg.into(),
        detail: msg.into(),
        details: Vec::new(),
        human: crate::api::has_cyrillic(msg),
    }
}

impl Backend for FakeBackend {
    fn server(&self) -> String {
        self.with(|s| s.server.clone())
    }
    fn set_server(&self, server: &str) -> Result<(), ApiError> {
        self.with(|s| {
            s.server = server.trim().trim_end_matches('/').to_string();
            s.servers.push(s.server.clone());
        });
        Ok(())
    }
    fn redeem_invite(&self, req: pb::RedeemInviteRequest) -> ApiFuture<pb::RedeemInviteResponse> {
        self.answer("RedeemInvite", |s| {
            s.redeems.push(req.clone());
            if pb::AuthMode::try_from(s.auth.mode) != Ok(pb::AuthMode::Local) {
                return Err(err(
                    Code::FailedPrecondition,
                    pb::Reason::Unspecified,
                    "Вход по приглашениям на этом сервере выключен.",
                ));
            }
            let code = crate::server::normalize_invite(&req.code);
            let Some(inv) = s.invites.get_mut(&code).filter(|i| !i.used) else {
                return Err(err(
                    Code::NotFound,
                    pb::Reason::LinkCodeInvalid,
                    "Приглашение не подошло: оно неверное, уже использовано или устарело.",
                ));
            };
            inv.used = true;
            let mut me = inv.me.clone();
            if !req.display_name.is_empty() {
                me.display_name = req.display_name.clone();
            }
            s.me = me.clone();
            let token = format!("hzs_{}", s.sessions.len() + 1);
            s.sessions.push(token.clone());
            Ok(pb::RedeemInviteResponse {
                session_token: token,
                me: Some(me),
            })
        })
    }
    fn sign_out(&self) -> ApiFuture<pb::SignOutResponse> {
        self.answer("SignOut", |s| {
            s.sign_outs += 1;
            s.sessions.clear();
            Ok(pb::SignOutResponse {})
        })
    }
    fn get_auth_config(&self) -> ApiFuture<pb::GetAuthConfigResponse> {
        self.answer("GetAuthConfig", |s| Ok(s.auth.clone()))
    }
    fn get_server_info(
        &self,
        _req: pb::GetServerInfoRequest,
    ) -> ApiFuture<pb::GetServerInfoResponse> {
        self.answer("GetServerInfo", |s| Ok(s.server_info.clone()))
    }
    fn get_me(&self) -> ApiFuture<pb::GetMeResponse> {
        self.answer("GetMe", |s| {
            Ok(pb::GetMeResponse {
                me: Some(s.me.clone()),
            })
        })
    }
    fn update_me(&self, req: pb::UpdateMeRequest) -> ApiFuture<pb::UpdateMeResponse> {
        self.answer("UpdateMe", |s| {
            if !req.timezone.is_empty() {
                s.me.timezone = req.timezone.clone();
            }
            s.update_me.push(req);
            Ok(pb::UpdateMeResponse {
                me: Some(s.me.clone()),
            })
        })
    }
    fn register_device(
        &self,
        req: pb::RegisterDeviceRequest,
    ) -> ApiFuture<pb::RegisterDeviceResponse> {
        self.answer("RegisterDevice", |s| {
            s.devices.push(req);
            Ok(pb::RegisterDeviceResponse {})
        })
    }
    fn delete_account(
        &self,
        _req: pb::DeleteAccountRequest,
    ) -> ApiFuture<pb::DeleteAccountResponse> {
        self.answer("DeleteAccount", |s| {
            s.deleted_account = true;
            Ok(pb::DeleteAccountResponse {})
        })
    }
    fn get_day(&self, _req: pb::GetDayRequest) -> ApiFuture<pb::GetDayResponse> {
        self.answer("GetDay", |s| Ok(s.day.clone()))
    }
    fn list_changes(&self, req: pb::ListChangesRequest) -> ApiFuture<pb::ListChangesResponse> {
        self.answer("ListChanges", |s| {
            s.change_requests.push(req);
            Ok(s.changes.pop_front().unwrap_or(pb::ListChangesResponse {
                next_seq: req.after_seq,
                ..Default::default()
            }))
        })
    }
    fn upload_photo(&self, req: pb::UploadPhotoRequest) -> ApiFuture<pb::UploadPhotoResponse> {
        self.answer("UploadPhoto", |s| {
            if req.data.is_empty() || req.client_photo_id.is_empty() {
                return Err(err(
                    Code::InvalidArgument,
                    pb::Reason::Unspecified,
                    "пустое фото",
                ));
            }
            s.upload_requests.push(req.clone());
            if let Some(p) = s.uploads.get(&req.client_photo_id) {
                return Ok(pb::UploadPhotoResponse {
                    photo: Some(p.clone()),
                    duplicate: true,
                });
            }
            let photo = pb::Photo {
                key: format!("k/{}", req.client_photo_id),
                width: req.width,
                height: req.height,
                taken_at: req.taken_at,
            };
            s.uploads.insert(req.client_photo_id.clone(), photo.clone());
            Ok(pb::UploadPhotoResponse {
                photo: Some(photo),
                duplicate: false,
            })
        })
    }
    fn submit_photo_group(
        &self,
        req: pb::SubmitPhotoGroupRequest,
    ) -> ApiFuture<pb::SubmitPhotoGroupResponse> {
        self.answer("SubmitPhotoGroup", |s| {
            s.submits.push(req.clone());
            if req.photo_keys.is_empty() || req.photo_keys.len() > 10 {
                return Err(err(
                    Code::InvalidArgument,
                    pb::Reason::Unspecified,
                    "1..10 фото",
                ));
            }
            if let Some(d) = s.drafts.values().find(|d| {
                d.client_group_id == req.client_group_id && !req.client_group_id.is_empty()
            }) {
                return Ok(pb::SubmitPhotoGroupResponse {
                    draft: Some(d.clone()),
                    duplicate: true,
                    joined: false,
                    joined_meal_id: 0,
                });
            }
            if let Some(d) = s
                .aliases
                .get(&req.client_group_id)
                .and_then(|id| s.drafts.get(id))
            {
                return Ok(pb::SubmitPhotoGroupResponse {
                    draft: Some(d.clone()),
                    duplicate: true,
                    joined: true,
                    joined_meal_id: 0,
                });
            }
            let photos: Vec<pb::Photo> = req
                .photo_keys
                .iter()
                .map(|k| {
                    s.uploads
                        .values()
                        .find(|p| &p.key == k)
                        .cloned()
                        .unwrap_or(pb::Photo {
                            key: k.clone(),
                            ..Default::default()
                        })
                })
                .collect();
            // ADR-0004 §5.2, simply: an open photo draft whose photos are within 45 minutes of these.
            const WINDOW: i64 = 45 * 60_000;
            let near = (req.join_nearby && req.origin != pb::DraftOrigin::Auto as i32)
                .then(|| photo_span(&photos))
                .flatten()
                .and_then(|(t0, t1)| {
                    s.drafts.values().find_map(|d| {
                        use pb::DraftStatus as S;
                        let st = S::try_from(d.status).unwrap_or(S::Unspecified);
                        if !matches!(
                            st,
                            S::Queued | S::Processing | S::Ready | S::NeedsAnswer | S::Failed
                        ) {
                            return None;
                        }
                        let (a, b) = photo_span(&d.photos)?;
                        let gap = (t0 - b).max(a - t1).max(0);
                        (gap <= WINDOW).then_some(d.id)
                    })
                });
            if let Some(id) = near {
                let d = s.drafts.get_mut(&id).expect("found above");
                d.photos.extend(photos);
                d.joins.push(pb::DraftJoin {
                    client_group_id: req.client_group_id.clone(),
                    photo_keys: req.photo_keys.clone(),
                    origin: req.origin,
                    at: None,
                });
                d.version += 1;
                d.status = pb::DraftStatus::Queued as i32;
                let d = d.clone();
                s.aliases.insert(req.client_group_id.clone(), id);
                return Ok(pb::SubmitPhotoGroupResponse {
                    draft: Some(d),
                    duplicate: false,
                    joined: true,
                    joined_meal_id: 0,
                });
            }
            s.next_draft += 1;
            let id = s.next_draft;
            let d = pb::Draft {
                id,
                version: 1,
                origin: req.origin,
                status: pb::DraftStatus::Queued as i32,
                photos,
                caption: req.caption.clone(),
                client_group_id: req.client_group_id.clone(),
                hint: req.hint,
                ..Default::default()
            };
            s.drafts.insert(id, d.clone());
            Ok(pb::SubmitPhotoGroupResponse {
                draft: Some(d),
                duplicate: false,
                joined: false,
                joined_meal_id: 0,
            })
        })
    }
    fn add_photos_to_draft(
        &self,
        req: pb::AddPhotosToDraftRequest,
    ) -> ApiFuture<pb::AddPhotosToDraftResponse> {
        self.answer("AddPhotosToDraft", |s| {
            s.adds.push(req.clone());
            let Some(d) = s.drafts.get_mut(&req.draft_id) else {
                return Err(err(
                    Code::NotFound,
                    pb::Reason::Unspecified,
                    "черновика нет",
                ));
            };
            use pb::DraftStatus as S;
            if !matches!(
                S::try_from(d.status).unwrap_or(S::Unspecified),
                S::Queued | S::Processing | S::Ready | S::NeedsAnswer
            ) {
                return Err(err(
                    Code::FailedPrecondition,
                    pb::Reason::Unspecified,
                    "черновик уже закрыт",
                ));
            }
            for k in &req.photo_keys {
                d.photos.push(pb::Photo {
                    key: k.clone(),
                    ..Default::default()
                });
            }
            d.version += 1;
            d.status = S::Queued as i32;
            Ok(pb::AddPhotosToDraftResponse {
                draft: Some(d.clone()),
            })
        })
    }
    fn list_drafts(&self, req: pb::ListDraftsRequest) -> ApiFuture<pb::ListDraftsResponse> {
        self.answer("ListDrafts", |s| {
            let mut drafts: Vec<pb::Draft> = s
                .drafts
                .values()
                .filter(|d| req.include_closed || open(d.status))
                .cloned()
                .collect();
            drafts.reverse();
            let open_count = s
                .drafts
                .values()
                .filter(|d| {
                    matches!(
                        pb::DraftStatus::try_from(d.status).unwrap_or(pb::DraftStatus::Unspecified),
                        pb::DraftStatus::Ready
                            | pb::DraftStatus::NeedsAnswer
                            | pb::DraftStatus::Failed
                    )
                })
                .count() as i32;
            Ok(pb::ListDraftsResponse { drafts, open_count })
        })
    }
    fn confirm_drafts(
        &self,
        req: pb::ConfirmDraftsRequest,
    ) -> ApiFuture<pb::ConfirmDraftsResponse> {
        self.answer("ConfirmDrafts", |s| {
            s.confirms.push(req.clone());
            let mut results = Vec::new();
            for r in &req.drafts {
                let ok = match s.drafts.get_mut(&r.draft_id) {
                    Some(d)
                        if d.version == r.version && d.status == pb::DraftStatus::Ready as i32 =>
                    {
                        d.status = pb::DraftStatus::Confirmed as i32;
                        d.meal_ids = vec![r.draft_id * 10];
                        true
                    }
                    _ => false,
                };
                results.push(pb::ConfirmDraftResult {
                    draft_id: r.draft_id,
                    ok,
                    error: if ok {
                        String::new()
                    } else {
                        "Черновик изменился".into()
                    },
                    meal_ids: if ok { vec![r.draft_id * 10] } else { vec![] },
                    water_ids: vec![],
                });
            }
            let open_count = s
                .drafts
                .values()
                .filter(|d| {
                    matches!(
                        pb::DraftStatus::try_from(d.status),
                        Ok(pb::DraftStatus::Ready | pb::DraftStatus::NeedsAnswer)
                    )
                })
                .count() as i32;
            Ok(pb::ConfirmDraftsResponse {
                results,
                open_count,
            })
        })
    }
    fn report_weights(
        &self,
        req: pb::ReportWeightsRequest,
    ) -> ApiFuture<pb::ReportWeightsResponse> {
        self.answer("ReportWeights", |s| {
            let n = req.samples.len() as i32;
            s.weights.push(req);
            Ok(pb::ReportWeightsResponse {
                accepted: n,
                ..Default::default()
            })
        })
    }
    fn import_workouts(
        &self,
        req: pb::ImportWorkoutsRequest,
    ) -> ApiFuture<pb::ImportWorkoutsResponse> {
        self.answer("ImportWorkouts", |s| {
            let n = req.workouts.len() as i32;
            s.workouts.push(req);
            Ok(pb::ImportWorkoutsResponse {
                imported: n,
                ..Default::default()
            })
        })
    }
    fn report_daily_activity(
        &self,
        req: pb::ReportDailyActivityRequest,
    ) -> ApiFuture<pb::ReportDailyActivityResponse> {
        self.answer("ReportDailyActivity", |s| {
            s.daily.push(req);
            Ok(pb::ReportDailyActivityResponse {})
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------
// A gRPC server over HTTP/2 cleartext, for the server probe
// ---------------------------------------------------------------------------------------------------------------

/// What [`FakeGrpc`] answers to one request path.
#[derive(Clone, Debug)]
pub enum Reply {
    /// A protobuf message (encoded), then `grpc-status: 0`.
    Message(Vec<u8>),
    /// A gRPC error without a message body (a trailers-only answer).
    Status(Code, &'static str),
    /// A plain HTTP answer without any grpc-status (a website, a proxy's page).
    Http(u16),
    /// Nothing, ever (a server that accepted the call and went silent).
    Silent,
}

impl Reply {
    pub fn message(m: &impl prost::Message) -> Self {
        Reply::Message(m.encode_to_vec())
    }
}

/// A tiny gRPC server (h2c on a loopback port): every request is answered by `route(path)`. Lives until dropped.
pub struct FakeGrpc {
    pub url: String,
    task: tokio::task::AbortHandle,
}

impl Drop for FakeGrpc {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeGrpc {
    pub fn start(route: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let route = Arc::new(route);
        let task = crate::rt::rt().spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let mut conns = tokio::task::JoinSet::new();
            while let Ok((sock, _)) = listener.accept().await {
                let route = route.clone();
                conns.spawn(serve_h2(sock, route));
            }
        });
        Self {
            url,
            task: task.abort_handle(),
        }
    }
}

async fn serve_h2(sock: tokio::net::TcpStream, route: Arc<dyn Fn(&str) -> Reply + Send + Sync>) {
    let Ok(mut conn) = h2::server::handshake(sock).await else {
        return;
    };
    let mut streams = tokio::task::JoinSet::new();
    while let Some(Ok((req, respond))) = conn.accept().await {
        let reply = route(req.uri().path());
        streams.spawn(answer_h2(req.into_body(), respond, reply));
    }
}

async fn answer_h2(
    mut body: h2::RecvStream,
    mut respond: h2::server::SendResponse<bytes::Bytes>,
    reply: Reply,
) {
    while let Some(Ok(chunk)) = body.data().await {
        let _ = body.flow_control().release_capacity(chunk.len());
    }
    let grpc = |status: u16| {
        http::Response::builder()
            .status(status)
            .header("content-type", "application/grpc")
    };
    match reply {
        Reply::Silent => std::future::pending::<()>().await,
        Reply::Http(status) => {
            let resp = http::Response::builder()
                .status(status)
                .header("content-type", "text/html")
                .body(())
                .unwrap();
            if let Ok(mut send) = respond.send_response(resp, false) {
                let _ = send.send_data(
                    bytes::Bytes::from_static(b"<html>nothing here</html>"),
                    true,
                );
            }
        }
        Reply::Message(m) => {
            let Ok(mut send) = respond.send_response(grpc(200).body(()).unwrap(), false) else {
                return;
            };
            let mut frame = Vec::with_capacity(5 + m.len());
            frame.push(0);
            frame.extend_from_slice(&(m.len() as u32).to_be_bytes());
            frame.extend_from_slice(&m);
            let _ = send.send_data(bytes::Bytes::from(frame), false);
            let mut trailers = http::HeaderMap::new();
            trailers.insert("grpc-status", http::HeaderValue::from_static("0"));
            let _ = send.send_trailers(trailers);
        }
        Reply::Status(code, message) => {
            let resp = grpc(200)
                .header("grpc-status", (code as i32).to_string())
                .header("grpc-message", crate::auth::enc(message))
                .body(())
                .unwrap();
            let _ = respond.send_response(resp, true);
        }
    }
}

/// A TCP server that answers whatever comes with an HTTP/1.1 error and closes (a website without HTTP/2).
pub struct Http1Only {
    pub url: String,
    stop: Arc<AtomicBool>,
}

impl Drop for Http1Only {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Http1Only {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let stop = Arc::new(AtomicBool::new(false));
        let sp = stop.clone();
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 512];
                        let _ = stream.read(&mut buf);
                        let _ = stream.write_all(
                            b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/html\r\nContent-Length: 11\r\nConnection: close\r\n\r\nBad Request",
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        Self { url, stop }
    }
}

/// A TCP server that accepts connections and never says a byte.
pub struct SilentTcp {
    pub url: String,
    stop: Arc<AtomicBool>,
}

impl Drop for SilentTcp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl SilentTcp {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let stop = Arc::new(AtomicBool::new(false));
        let sp = stop.clone();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((s, _)) => held.push(s),
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self { url, stop }
    }
}
