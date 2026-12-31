//! The server the app talks to (ADR-0002) answered by the core: «Проверить» (`Core::probe_server`), «Подключиться»
//! (`Core::switch_server`: only while signed out, the previous server's state wiped, the screens' state of the
//! person with it), the invite entry (`Session::redeem_invite`), «Сменить сервер» of S32 (the sign-out, then the
//! sheet over S01), join links, and the administrator's invites of a server in local mode (a new person, or a new
//! login into the administrator's own account: `for_user_id`). A page the server links to (its privacy policy) is opened
//! only over `https://` (or `http://` on the home network): never another app's scheme, a phone number, a file.

use gpui::Context;
use hz_core::{
    auth::SessionView,
    pb,
    server::{AuthMode, JoinLink, ServerAddr, ServerInfo, same_server, url_safety},
    time::now_ms,
};

use super::{LiveApp, map, rpc, state::UiState};
use crate::{
    icons::Ic,
    screens::{
        entry::server::{ProbeFail, ServerIntent, ServerView, redeem_message},
        settings::account::{AccountData, InviteFor},
    },
    shell::routes::Sheet,
    stores::Gate,
};

/// A page the server links to, if the app may open it: `https://`, or `http://` on the home network; "" otherwise.
pub(crate) fn safe_page(url: &str) -> String {
    let url = url.trim();
    if url_safety(url).is_ok() {
        url.to_string()
    } else {
        if !url.is_empty() {
            log::warn!("live: the server's page {url:?} is not opened (not https)");
        }
        String::new()
    }
}

/// The privacy policy of the server of `view`: its own page, or the build's own server's `/privacy` before that
/// server said so.
pub(crate) fn privacy_of(view: &SessionView, on_default: bool) -> String {
    let own = view
        .server_info
        .as_ref()
        .map(|i| i.privacy_url.trim().to_string())
        .filter(|u| !u.is_empty());
    match own {
        Some(u) => safe_page(&u),
        None if on_default && !view.server.is_empty() => {
            format!("{}/privacy", view.server.trim_end_matches('/'))
        }
        None => String::new(),
    }
}

/// The server's bot exists (its import key): what the onboarding and S32 offer of Telegram.
pub(crate) fn telegram_of(view: &SessionView) -> bool {
    view.server_info
        .as_ref()
        .is_none_or(|i| ServerInfo::from(i).telegram_import())
}

/// How long an invite made in the app opens the server: 7 days (what its sheet says).
const INVITE_HOURS: i32 = 7 * 24;

impl LiveApp {
    /// The server as the screens name it, from a view of the session.
    pub(super) fn server_view_of(&self, view: &SessionView) -> ServerView {
        let Some(core) = self.core() else {
            return ServerView::default();
        };
        let default = core.default_server();
        let official = !default.is_empty() && same_server(&view.server, default);
        let issuer = core
            .session
            .auth_config()
            .map(|c| c.issuer)
            .unwrap_or_default();
        if view.server.is_empty() {
            return ServerView::default();
        }
        map::server_view(
            &view.server,
            view.server_info.as_ref(),
            view.auth_mode,
            &issuer,
            official,
        )
    }

    /// Every view of the session: the server's names on the screens, the privacy policy of the consent, whether
    /// its bot exists.
    pub(super) fn show_server(&mut self, view: &SessionView, cx: &mut Context<Self>) {
        let server = self.server_view_of(view);
        let privacy = privacy_of(view, server.official);
        let telegram = telegram_of(view);
        self.stores
            .session
            .update(cx, |s, cx| s.set_server(server, cx));
        self.stores.account.update(cx, |a, cx| {
            if a.device.privacy_url != privacy || a.device.telegram != telegram {
                a.device.privacy_url = privacy;
                a.device.telegram = telegram;
                cx.notify();
            }
        });
        // The server's containers (ADR-0005): the buttons come from the cached list until it is read again.
        let containers = view
            .server_info
            .as_ref()
            .is_some_and(|i| ServerInfo::from(i).water_containers);
        let was = self.stores.containers.read(cx).supported;
        self.stores
            .containers
            .update(cx, |c, cx| c.set_supported(containers, cx));
        if containers && !was {
            self.refresh_containers(cx);
        }
        // «Сообщить о проблеме» (ADR-0006): the service, the contact, the shake.
        self.feedback_server(view.server_info.as_ref(), cx);
    }

    pub(super) fn server_intent(&mut self, intent: ServerIntent, cx: &mut Context<Self>) {
        match intent {
            ServerIntent::Probe { url, generation } => self.probe_server(url, generation, cx),
            ServerIntent::Connect { url } => self.connect_server(url, cx),
            ServerIntent::Redeem { code, name } => self.redeem_invite(code, name, cx),
            ServerIntent::SignOutAndChange => self.sign_out_then_change(cx),
        }
    }

    fn probe_server(&mut self, url: String, generation: u64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let addr = match ServerAddr::parse(&url) {
            Ok(a) => a,
            Err(e) => {
                self.stores.server.update(cx, |s, cx| {
                    s.probed(generation, Err((ProbeFail::Unreachable, e.to_string())), cx)
                });
                return;
            }
        };
        let default = core.default_server().to_string();
        let official = !default.is_empty() && same_server(&url, &default);
        cx.spawn(async move |this, cx| {
            let res = core.probe_server(&addr).await;
            let _ = this.update(cx, |a, cx| {
                if let Err(e) = &res {
                    log::info!("live: probe of {}: {e:?}", addr.host());
                }
                let result = res
                    .map(|p| map::probe_view(&p, official))
                    .map_err(|e| (ProbeFail::of(&e), e.to_string()));
                a.stores
                    .server
                    .update(cx, |s, cx| s.probed(generation, result, cx));
            });
        })
        .detach();
    }

    fn connect_server(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let Ok(addr) = ServerAddr::parse(&url) else {
            return;
        };
        let store = core.store.clone();
        cx.spawn(async move |this, cx| {
            let res = core.switch_server(&addr).await;
            if res.is_ok() {
                // The screens' state of the previous server's person goes with it.
                let _ = store.remove::<UiState>();
            }
            let _ = this.update(cx, |a, cx| match res {
                Ok(view) => {
                    a.ui = UiState::default();
                    a.loaded_owner = None;
                    a.me = None;
                    let today = a.today;
                    a.stores
                        .account
                        .update(cx, |s, cx| s.load(AccountData::empty(today), cx));
                    a.show_server(&view, cx);
                    let server = a.server_view_of(&view);
                    log::info!("live: on {} now ({:?})", server.host, server.mode);
                    a.stores
                        .server
                        .update(cx, |s, cx| s.connected(Ok(server), cx));
                    // A server without a sign-in answers `Me` inside the switch: that view may have come before the
                    // clearing above, so it is applied again (else the account and the device stay empty).
                    let now = core.session.view();
                    if now.state.me().is_some() {
                        a.on_session(now, cx);
                    }
                }
                Err(e) => {
                    log::warn!("live: the server did not change: {e}");
                    a.stores
                        .server
                        .update(cx, |s, cx| s.connected(Err(e.to_string()), cx));
                }
            });
        })
        .detach();
    }

    fn redeem_invite(&mut self, code: String, name: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |this, cx| {
            let res = core.session.redeem_invite(&code, &name).await;
            let _ = this.update(cx, |a, cx| match res {
                // The session's view moves the gate (the consent, the app).
                Ok(_) => a.stores.server.update(cx, |s, cx| s.redeemed(Ok(()), cx)),
                Err(e) => {
                    log::info!("live: RedeemInvite failed: {:?} {:?}", e.code, e.reason);
                    let message = redeem_message(&e);
                    a.stores
                        .server
                        .update(cx, |s, cx| s.redeemed(Err(message), cx));
                }
            });
        })
        .detach();
    }

    /// S32 «Выйти и сменить»: the same sign-out as «Выйти», then «Свой сервер» over S01.
    fn sign_out_then_change(&mut self, cx: &mut Context<Self>) {
        self.stores.server.update(cx, |s, cx| s.ask_sheet(cx));
        self.sign_out(cx);
    }

    /// A join link: the login with its server and code filled in (signed out); nothing is redeemed by itself.
    /// Signed in, the person is told how to use it.
    pub(super) fn open_join(&mut self, join: JoinLink, cx: &mut Context<Self>) {
        let current = self.stores.session.read(cx).server.clone();
        let target = ServerAddr::parse(&join.server)
            .map(|a| a.url())
            .unwrap_or_else(|_| join.server.clone());
        let same = join.server.is_empty() || current.is(&target);
        match self.gate {
            Gate::SignedOut => {
                if same && current.mode == AuthMode::Local {
                    // The server it names is this one: straight to the invite entry, the code filled in.
                    self.stores.server.update(cx, |s, cx| {
                        s.open_code(&join.code, cx);
                    });
                    self.nav.update(cx, |n, cx| n.open_sheet(Sheet::Redeem, cx));
                } else {
                    let server = if join.server.is_empty() {
                        current.url.clone()
                    } else {
                        join.server.clone()
                    };
                    self.stores
                        .server
                        .update(cx, |s, cx| s.open_join(&server, &join.code, cx));
                    self.nav.update(cx, |n, cx| n.open_sheet(Sheet::Server, cx));
                }
            }
            Gate::Restoring => self.pending_link = Some(hz_core::Link::Join(join)),
            _ => {
                let text = if same {
                    t!(
                        "Ты уже вошёл на этот сервер: приглашение нужно для другого телефона.",
                        "You're already signed in to this server: the invite is for another phone."
                    )
                    .to_string()
                } else {
                    let host = ServerAddr::parse(&join.server)
                        .map(|a| a.host())
                        .unwrap_or_else(|_| join.server.clone());
                    tf!(
                        "Приглашение на сервер {host}: чтобы войти по нему, сначала выйди — «Настройки», «Сервер».",
                        "An invite to the server {host}: to use it, sign out first — Settings, Server."
                    )
                };
                self.info(Ic::Info, text, cx);
            }
        }
    }

    /// S35 of a server in local mode: the open invites.
    pub(super) fn load_invites(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            admin.list_invites(pb::ListInvitesRequest {
                include_used: false
            })
        );
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let now = now_ms();
                let mut list: Vec<_> = r
                    .invites
                    .iter()
                    .filter_map(|i| map::invite(i, now, &tz))
                    .collect();
                list.sort_by_key(|x| std::cmp::Reverse(x.id));
                a.stores.account.update(cx, |s, cx| s.set_invites(list, cx));
            }
            Err(e) => a.error(e.message, cx),
        });
    }

    /// «Создать»: a new person's invite, or a new login into the administrator's own account. Seven days, as the
    /// sheet says.
    pub(super) fn create_invite(
        &mut self,
        name: String,
        admin: bool,
        whom: InviteFor,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let for_user_id = match whom {
            InviteFor::New => 0,
            InviteFor::Me => {
                let id = core.session.state().me().map(|m| m.user_id).unwrap_or(0);
                if id == 0 {
                    self.stores.account.update(cx, |s, cx| {
                        s.invite_created(
                            Err(t!(
                                "Не знаю твой аккаунт: обнови экран и попробуй ещё раз.",
                                "I don't know your account: refresh the screen and try again."
                            )
                            .into()),
                            cx,
                        )
                    });
                    return;
                }
                id
            }
        };
        let req = pb::CreateInviteRequest {
            display_name: name,
            admin,
            ttl_hours: INVITE_HOURS,
            for_user_id,
        };
        let fut = rpc!(core, admin.create_invite(req));
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| {
            let result = match res {
                Ok(r) => map::created_invite(&r, now_ms(), &tz).ok_or_else(|| {
                    t!(
                        "Сервер не прислал код приглашения. Попробуй ещё раз.",
                        "The server didn't send an invite code. Please try again."
                    )
                    .to_string()
                }),
                Err(e) => Err(e.message),
            };
            a.stores
                .account
                .update(cx, |s, cx| s.invite_created(result, cx));
        });
    }

    pub(super) fn revoke_invite(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            admin.revoke_invite(pb::RevokeInviteRequest { invite_id: id })
        );
        self.call(cx, fut, |a, res, cx| {
            if let Err(e) = res {
                a.stores
                    .account
                    .update(cx, |s, cx| s.revoke_failed(&e.message, cx));
            }
        });
    }

    pub(super) fn share_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let system = core.platform.system.clone();
        cx.spawn(async move |this, cx| {
            if let Err(e) = system.share_text(text).await {
                log::info!("live: share failed: {e}");
                let _ = this.update(cx, |a, cx| {
                    a.error(
                        t!(
                            "Не открылось окно «Поделиться» — скопируй код и отправь его сам.",
                            "The Share sheet didn't open — copy the code and send it yourself."
                        ),
                        cx,
                    )
                });
            }
        })
        .detach();
    }
}
