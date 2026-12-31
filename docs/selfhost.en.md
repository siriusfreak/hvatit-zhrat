# Running your own «Хватит жрать» server

*По-русски: [selfhost.md](selfhost.md).*

«Хватит жрать» is a food-diary app for iOS and Android plus the server behind it. One server is one diary
service for its own people: a family, friends, a team. Every server has its own accounts and data, and the app
connects to any compatible server: the address is typed on the sign-in screen or arrives with an invite link. The
official build of the app opens on the author's server (`hvatit.siriusfrk.me`); switching takes one tap.

This guide is for whoever runs a server (the operator). The decisions behind it are in
[ADR-0002](app/ADR-0002-selfhost-opensource.md) (Russian); every variable is in
[configs/.env.example](../configs/.env.example). The app itself is in Russian for now.

- [1. Requirements](#1-requirements)
- [2. Quick start](#2-quick-start)
- [3. The first administrator and invites](#3-the-first-administrator-and-invites)
- [4. Signing in with OpenID Connect](#4-signing-in-with-openid-connect)
- [5. AI](#5-ai)
- [6. Photo storage](#6-photo-storage)
- [7. The Telegram bot and diary import](#7-the-telegram-bot-and-diary-import)
- [8. Backups and upgrades](#8-backups-and-upgrades)
- [9. Connecting the app](#9-connecting-the-app)
- [10. The operator and people's data](#10-the-operator-and-peoples-data)
- [11. Your own fork of the app](#11-your-own-fork-of-the-app)
- [12. Kubernetes](#12-kubernetes)
- [13. Troubleshooting](#13-troubleshooting)

## 1. Requirements

- **A Linux machine** (x86-64 or arm64, a Raspberry Pi 4/5 with a 64-bit OS included): one core and 1 GB of memory
  are enough for a family, 2 GB leave headroom. Disk: the database takes megabytes, photos about 1 GB a year per
  person who photographs their food a few times a day.
- **Docker with Compose v2** (`docker compose version`).
- **A name on the internet**, for a server people reach from outside their home: a domain or subdomain whose A or
  AAAA record points at the machine, with ports 80 and 443 open. Caddy gets the Let's Encrypt certificate itself.
  A server for the home network only needs no name (see [«Only at home»](#only-at-home)).
- **AI**: an Anthropic (Claude) API key, or any OpenAI-compatible server: OpenAI, OpenRouter, vLLM, Ollama. To look
  around first, you can start without any AI: `HZ_FAKE_AGENT=1`.
- **The app** on a phone: the official one from the App Store or Google Play, or
  [your own build](#11-your-own-fork-of-the-app).

The server is one Go binary, `foodbot`, in the image `ghcr.io/siriusfreak/hvatit-zhrat` (or built from this
repository): `foodbot api` answers the app over gRPC (port 9090) and serves the web pages (port 8080), and its
background workers turn photos into draft meals. Next to it run PostgreSQL and Caddy, which takes HTTPS and splits
the requests between the two ports.

## 2. Quick start

```bash
git clone https://github.com/siriusfreak/hvatit-zhrat.git
cd hvatit-zhrat/deploy/compose
cp .env.example .env && chmod 600 .env
```

Four things in `.env` are enough to start (everything else is documented in the file):

```bash
PUBLIC_BASE_URL=https://food.example.org     # your name, no trailing slash
POSTGRES_PASSWORD=…                          # openssl rand -hex 24: letters and digits only
ANTHROPIC_API_KEY=…                          # or OPENAI_* (section 5), or HZ_FAKE_AGENT=1 for a trial
SITE_OPERATOR_NAME=Jane Doe                  # who is responsible for the data (section 10), and SUPPORT_CONTACT…
```

```bash
docker compose up -d                              # builds the image from this checkout and starts everything
docker compose ps                                 # api turns "healthy" within seconds
docker compose exec api foodbot invite --admin    # the first administrator's invite code
```

Open `https://food.example.org` in a browser: the server's start page, with its privacy policy (`/privacy`)
naming you as the operator. Then the app (section 9).

What runs: `postgres` (the database, volume `pgdata`), `api` (the server, photos on volume `photos`), `caddy`
(HTTPS, volume `caddy_data` with the certificates). Only Caddy is reachable from outside. The Telegram bot and S3
storage are profiles (`COMPOSE_PROFILES=telegram,s3`, sections 6 and 7). Instead of building from source you can
use the published image: `HVATIT_IMAGE=ghcr.io/siriusfreak/hvatit-zhrat:<version>` with `HVATIT_PULL_POLICY=missing`.

On a server with [Coolify](https://coolify.io): a ready stack and a step-by-step guide, by mouse or through its API,
in [deploy-coolify.en.md](deploy-coolify.en.md).

### Only at home

Without a name on the internet the server runs over plain HTTP in the home network:

```bash
PUBLIC_BASE_URL=http://192.168.1.10     # the machine's address in the home network, or http://hvatit.lan
```

Caddy then listens on port 80 only and speaks HTTP/2 without TLS (h2c), which gRPC needs. The app allows `http://`
only to home addresses (private ranges such as 192.168.x.x, 10.x.x.x, 172.16–31.x.x, fc00::/7; `localhost`; names
ending in `.lan`, `.local`, `.home.arpa`, `.internal`; names without a dot) and warns that photos and the session
cross the network unencrypted. A certificate of your own CA (`tls internal`, self-signed) does not help: the app
trusts public certificate authorities only. HTTPS at home means a real domain and Caddy's DNS challenge (a Caddy
build with your DNS provider's module, `tls { dns … }`).

## 3. The first administrator and invites

By default the server needs no external sign-in service (`HZ_AUTH=local`): one-time invites let people in, and
every phone gets a session of its own. There are no passwords. An invite code is `XXXX-XXXX-XXXX` (60 bits), works
once and for 7 days by default; the server keeps only its hash, so a code cannot be shown again, only replaced.

### The first administrator

```bash
docker compose exec api foodbot invite --admin
```

It prints a code and a link `https://food.example.org/join#code=…`. In the app: on the sign-in screen «Сменить»
(change) → the server's address → «Проверить» (check) → «Подключиться» (connect) → «Войти по приглашению» (sign in
with an invite) → the code and a name. Or open the link on a phone with the app installed: the server and the code
are filled in. The code sits in the link's fragment (after `#`), so it never reaches the server's or a proxy's logs.

### Inviting people

In the administrator's app: Settings (the avatar on «Сегодня») → «Админ: люди и объявления» → «Пригласить» → a
name (optional) and, if wanted, administrator rights → «Создать». The code is shown once; «Поделиться ссылкой»
shares the link with the code. The same screen lists the open invites (with «Отозвать», revoke), the people, their
access, and announcements to everyone.

From the command line:

```bash
docker compose exec api foodbot invite --name "Mum"               # a new person
docker compose exec api foodbot invite --name "Sasha" --ttl 48h   # valid for two days (1h to 720h)
docker compose exec api foodbot invite --admin --name "Tanya"     # another administrator
```

### A lost phone, signing out, blocking

- **A second device, or back after signing out.** An invite into an existing account opens its whole diary, so an
  administrator makes one in the app only for themselves («Люди» → their own row → «Новый вход для себя»). For
  anyone else the operator makes it: `foodbot invite --for-user <id>` (a person's id is in the output of
  `foodbot sessions`). Before signing out, the app offers administrators to make such a code for themselves first:
  without another administrator, the operator is the only way back.
- **Who is signed in where:** `docker compose exec api foodbot sessions` (open sessions) and
  `foodbot sessions --user <id>` (all of one person's sessions, ended ones included).
- **Cut off a lost phone** without blocking the person: `foodbot sessions --user <id> --revoke-all`, then
  `foodbot invite --for-user <id>` for the new phone.
- **Blocking** («Люди» → the person → «Закрыть доступ», or the bot's administrators with a button in Telegram) ends
  all of the person's sessions at once: open streams close within 30 seconds. «Открыть доступ» does not bring the
  sessions back: they need a new invite (`foodbot invite --for-user <id>`).

## 4. Signing in with OpenID Connect

If you already run a sign-in service (Keycloak, Authentik, Zitadel: any OpenID Connect provider with JWT access
tokens), the server can accept its tokens instead of invites: `HZ_AUTH=oidc`. The provider then only proves who
someone is; access is decided by the server's database: a new account waits for an administrator's approval (in
the app, or with a button in Telegram) unless the token carries the role `OIDC_APPROVE_ROLE`; the role
`OIDC_ADMIN_ROLE` makes an administrator.

To let a group in without approval: `foodbot open-signup --slots 100 --ttl 720h` (inside the API container). The next
100 new accounts get access at once, whoever signs in; `--close` ends it early, and without flags the command says how
many places are taken. One link for everybody is the page `/beta`, built from `IOS_APP_URL`, `ANDROID_APP_URL` and
`ANDROID_TESTERS_URL`.

One client in the provider serves every copy of the app:

| Setting | Value |
|---|---|
| Client type | public (no secret), authorization code + PKCE (S256) |
| Redirect URIs | `ru.siriusfrk.hvatit:/oauth2/callback` (the phones; a [fork](#11-your-own-fork-of-the-app) has its own scheme) and, for the developers' desktop build, `http://127.0.0.1:33420/callback` |
| Scopes | `openid profile email offline_access` (`offline_access` keeps people signed in for weeks; without it, until the provider's browser session ends; drop it from `OIDC_SCOPES` if the provider does not know it) |
| Access token | a JWT signed with a key of the provider's JWKS; `aud` contains `OIDC_AUDIENCE` (default: the client id), `azp` or `client_id` is the client id |
| Roles | in the access token, at the path `OIDC_ROLES_CLAIM` |

The server reads `sub`, the name, `preferred_username` and the e-mail from the token, checks the signature, `iss`,
`aud`, `azp` and the expiry, and refuses ID tokens (by `typ`, `at_hash`, `c_hash`, `s_hash`). The app gets the
issuer, client id and scopes from the server (`GetAuthConfig`) and reads the provider's discovery document itself;
every URL in it must be `https://` (or a home `http://`).

### Keycloak

1. Clients → Create client: OpenID Connect, Client ID `hvatit`. Client authentication off, Standard flow on,
   Direct access grants off.
2. Valid redirect URIs: `ru.siriusfrk.hvatit:/oauth2/callback` and `http://127.0.0.1:33420/callback`; Web origins
   empty. Advanced → Proof Key for Code Exchange Code Challenge Method: `S256`.
3. Client scopes → `hvatit-dedicated` → Add mapper → By configuration → Audience: Included Client Audience
   `hvatit`, Add to access token on (otherwise `aud` lacks `hvatit`). Keep `offline_access` optional.
4. Realm roles `hvatit` (let in without approval) and `hvatit-admin` (the app's administrators); assign them.

```bash
HZ_AUTH=oidc
OIDC_ISSUER=https://id.example.org/realms/<realm>     # old Keycloak versions: …/auth/realms/<realm>
OIDC_CLIENT_ID=hvatit
OIDC_ROLES_CLAIM=realm_access.roles
```

### Authentik

1. Applications → Create with provider → OAuth2/OpenID Provider: Client type Public, Client ID `hvatit` (or the
   generated one, then the same in `OIDC_CLIENT_ID`), Redirect URIs (strict) `ru.siriusfrk.hvatit:/oauth2/callback`
   and `http://127.0.0.1:33420/callback`, Signing Key: any certificate (tokens are signed with RS256).
2. Scopes: `openid`, `profile`, `email` and `offline_access`.
3. Groups `hvatit` and `hvatit-admin` (or your own names in `OIDC_APPROVE_ROLE` / `OIDC_ADMIN_ROLE`): the roles
   arrive in the `groups` claim.

```bash
HZ_AUTH=oidc
OIDC_ISSUER=https://id.example.org/application/o/<slug>/
OIDC_CLIENT_ID=hvatit
OIDC_ROLES_CLAIM=groups
```

### Zitadel

1. Project → New application → Native, authentication method PKCE. Redirect URIs:
   `ru.siriusfrk.hvatit:/oauth2/callback`; turn on Development Mode for `http://127.0.0.1:33420/callback`.
2. The application's Token Settings: Auth Token Type **JWT** (the default is an opaque Bearer token, which the
   server cannot verify) and «Add user roles to the access token» on. In the project's settings: «Assert Roles on
   Authentication».
3. Project roles `hvatit` and `hvatit-admin`, granted to people (Authorizations).

```bash
HZ_AUTH=oidc
OIDC_ISSUER=https://<instance>.zitadel.cloud          # or your Zitadel domain
OIDC_CLIENT_ID=<the application's client id>          # like 2945…@hvatit
OIDC_AUDIENCE=<the client id or the project id>
OIDC_ROLES_CLAIM=urn:zitadel:iam:org:project:roles
```

If your provider puts neither `azp` nor `client_id` into its tokens, set `OIDC_REQUIRE_AZP=false`: the audience is
then enough. The server fetches the keys from the discovery document's `jwks_uri`; in a cluster it may use an
internal address (`OIDC_JWKS_URL`), while `iss` is still checked against the public name.

## 5. AI

The AI recognises the food in photos, estimates grams and calories, reads receipts and asks follow-up questions.
The agent has three model roles: reasoning (the conversation and tool calls), fast (receipt lines, figures from web
pages) and vision, behind a separate `analyze_images` tool. All three come from one provider (`LLM_PROVIDER`).

### Claude (Anthropic)

```bash
ANTHROPIC_API_KEY=sk-ant-…
CLAUDE_MODEL=claude-sonnet-5-5          # reasoning
CLAUDE_FAST_MODEL=claude-haiku-5-5      # fast
CLAUDE_VISION_MODEL=claude-sonnet-5-5   # photos
CLAUDE_EFFORT=low                       # low | medium | high | xhigh | max
```

### OpenAI-compatible models, your own included

Any Chat Completions server works: OpenAI, OpenRouter, vLLM, Ollama, LiteLLM and other gateways.

```bash
LLM_PROVIDER=openai
OPENAI_BASE_URL=https://openrouter.ai/api/v1   # empty: api.openai.com
OPENAI_API_KEY=…                               # a server of your own may need none
OPENAI_MODEL=…                                 # reasoning: must support tool calls
OPENAI_FAST_MODEL=…                            # optional; empty: OPENAI_MODEL
OPENAI_VISION_MODEL=…                          # the photo model; empty: OPENAI_MODEL
OPENAI_VISION_BASE_URL=                        # when the vision model is on another server
```

Ollama on the same machine is `OPENAI_BASE_URL=http://host.docker.internal:11434/v1` (the compose file defines that
name on Linux too, where Ollama must listen beyond localhost: `OLLAMA_HOST=0.0.0.0`, with port 11434 closed to the
outside); in another container, its service name. The reasoning model must support tool calling. Small
local models are noticeably worse at portions and calories: try yours on your own photos before inviting people.

### What needs vision

| What | Model |
|---|---|
| Photos of meals and plates, photos of receipts and scales, the automatic upload from the gallery | vision (`CLAUDE_VISION_MODEL`, `OPENAI_VISION_MODEL`) |
| Meals in words ("two eggs and toast"), corrections, answers to questions, transcribed voice notes | reasoning only |
| PDF receipts (the text comes from the file) | reasoning and fast |

The reasoning model may be text-only: only the vision model sees images, through the tool. Without a vision model
everything works except photos, and photos are the app's main use.

### How the server names the AI to people

The app's consent screen and the privacy policy name where photos and texts go: «Anthropic (Claude)», or
`OPENAI_PROVIDER_NAME` («OpenRouter», «OpenAI»; empty: «OpenAI-совместимая модель», an OpenAI-compatible model)
together with the model server's host. Set `OPENAI_SELF_HOSTED=true` only if the model runs on your own hardware:
the pages then say photos and texts do not leave your infrastructure. A gateway that forwards to a cloud (LiteLLM,
OpenRouter) is not that.

People consent to exactly this description. When it changes (another provider, name or host), the server
withdraws the earlier consents at its next start and the app asks again; until then no photo goes to the AI.

### Voice, search, trial mode

- **Voice notes**: any OpenAI-compatible speech-to-text server: `WHISPER_BASE_URL`, `WHISPER_MODEL` (`whisper-1` at
  OpenAI), `WHISPER_LANGUAGE=ru`; `WHISPER_SELF_HOSTED=true` if it is yours. Recordings are not kept, only the
  text. Without it the app asks people to type.
- **Product lookup**: Open Food Facts always; with `TAVILY_API_KEY` the agent searches the web too.
- **No AI**: `HZ_FAKE_AGENT=1` makes deterministic placeholder drafts and needs no key. For checking an
  installation, not for people.

## 6. Photo storage

| | `STORAGE_BACKEND=fs` (default) | `STORAGE_BACKEND=s3` |
|---|---|---|
| Where | a directory on the `photos` volume | an S3 bucket: the bundled MinIO (`COMPOSE_PROFILES=s3`) or any S3-compatible store: AWS S3, Backblaze B2, Garage, MinIO |
| When | a family on one machine | a cluster, several machines, a replicated bucket |
| Backups | the volume, together with the database | the store's own means (versioning, replication) |

For S3: `S3_ENDPOINT` (`host:port` or with a scheme: `http://minio:9000`, `https://s3.eu-central-1.amazonaws.com`),
`S3_ACCESS_KEY`, `S3_SECRET_KEY`, `S3_BUCKET`, `S3_REGION`. The server creates the bucket itself if the key may.
The bundled MinIO takes `S3_ACCESS_KEY` and `S3_SECRET_KEY` (8 characters or more) as its own credentials. Moving
from one to the other is a copy of the files (`mc mirror`, `rclone`) while `api` is stopped: object keys are the
same in both.

## 7. The Telegram bot and diary import

The bot is optional. It keeps the same diary in Telegram and gives out a key that moves a bot diary into the app.

```bash
COMPOSE_PROFILES=telegram
TELEGRAM_TOKEN=123456:ABC…              # from @BotFather
TELEGRAM_ADMIN_USERS=12345678           # the bot administrators' Telegram ids (/whoami in the bot)
TELEGRAM_BOT_USERNAME=my_food_bot       # without @: the app offers the import only when it is set
```

The bot needs a real model (`HZ_FAKE_AGENT` does not apply to it) and there is exactly one per token: Telegram
delivers updates to one consumer. The app's server only sends with the token: notices to the administrators about
new accounts (the bot handles their approve and reject buttons) and announcements.

The import: a person sends `/app` to the bot and gets a code `XXXX-XXXX` valid for 15 minutes; in the app,
«Импорт из Telegram» with that code. If the app already has entries, it shows what will move and asks to confirm;
after linking, the bot's diary and the app's are the same one.

The bot has no AI consent screen of its own: whatever people send it goes to the model. The server's privacy policy
says so when `TELEGRAM_BOT_USERNAME` is set; tell the bot's people yourself as well (section 10).

## 8. Backups and upgrades

**What to back up:** the database (diaries, accounts, drafts) and the photos (the `photos` volume or the bucket).
Keep `.env` separately: it holds the passwords. Caddy's certificates come back by themselves.

```bash
# the database: a compressed dump, nightly from cron
docker compose exec -T postgres pg_dump -U hvatit -d hvatit -Fc > /backup/hvatit-$(date +%F).dump
# the photos (fs): an archive of the photos volume
docker compose run --rm --no-deps -v /backup:/backup photos-init \
  tar czf /backup/hvatit-photos-$(date +%F).tgz -C /data .
```

Keep the copies on another machine and test a restore. How long they live is the `BACKUP_RETENTION` the policy
states (section 10). Restoring on a fresh server:

```bash
docker compose up -d postgres
docker compose exec -T postgres pg_restore -U hvatit -d hvatit --clean --if-exists --no-owner < hvatit-2026-12-26.dump
docker compose run --rm --no-deps -v /backup:/backup photos-init \
  sh -c 'tar xzf /backup/hvatit-photos-2026-12-26.tgz -C /data && chown -R 65532:65532 /data'
docker compose up -d
```

**Upgrading the server.** First a database backup, then:

```bash
git pull && docker compose up -d            # built from source
# or a new tag in HVATIT_IMAGE, and
docker compose pull && docker compose up -d
```

The database schema migrates itself at start (under a lock: the bot and the server may start together). Going back
to an earlier version after a migration means restoring the dump. Newer Caddy and PostgreSQL releases of the same
line come with `docker compose pull`.

**A new major PostgreSQL version** (16 → 17) cannot open the old data files: dump, new volume, restore. Change the
image in `docker-compose.yml`, stop `api` and `bot`, take a dump, remove the `pgdata` volume (`docker compose down`,
`docker volume rm hvatit_pgdata`), start `postgres` and restore the dump as above.

**Upgrading the app** happens through the stores. The server tells the app its API revision: an app the server no
longer serves says «Нужно обновить приложение» (update the app). An older server still understands a newer app,
but people get new features only once the server is upgraded.

## 9. Connecting the app

1. On the sign-in screen: «Сервер: … · Сменить» (server: … · change).
2. «Свой сервер» (your own server): the address as people type it, `food.example.org`, `https://food.example.org`
   or a whole invite link («Вставить», paste, finds the address in a message). Without a scheme a home address gets
   `http://`, any other `https://`.
3. «Проверить» (check) shows the server's card: its name (`INSTANCE_NAME`), version, how one signs in, who
   recognises the photos, who runs the server and how to reach them. When something is wrong, the card says what:
   it does not answer, it is not a «Хватит жрать» server, the app needs an update, the certificate is not trusted,
   an unencrypted connection over the internet.
4. «Подключиться» (connect) → «Войти по приглашению» (with an invite), or the provider's sign-in with
   `HZ_AUTH=oidc`.

An invite link `https://food.example.org/join#code=…` opens a page with the code and an «Открыть в приложении»
(open in the app) button (`ru.siriusfrk.hvatit:/join?server=…&code=…`): the app opens the sign-in with that server
and code, but sends nothing by itself; the person taps «Войти». The server can be switched only while signed out;
everything the phone kept of the previous server is wiped then.

The app trusts public certificate authorities only and talks to the server over HTTP/2: the proxy in front of the
server must offer ALPN `h2` and must not cut long streams (`WatchDrafts` stays open while the app is open). The
bundled Caddy is set up that way.

## 10. The operator and people's data

If anyone besides you uses the server, you are the operator responsible for their data: a controller under the
GDPR in the EU, an «оператор персональных данных» in Russia. A food diary and body weight are health data. What the
server does for you and what is left to you (this is not legal advice):

- **AI consent.** The app asks for it on a separate screen before the first photo goes out (as App Store guideline
  5.1.2(i) and the GDPR require), naming the AI provider and you. Without consent the server does not take photos
  for recognition; when the provider changes, it asks again (section 5).
- **The privacy policy** is your server's `/privacy`, built from settings: `SITE_OPERATOR_NAME` (who you are),
  `SUPPORT_CONTACT` (an e-mail address or a page for questions, data access and deletion), `DATA_LOCATION` (the
  server's country), `LOG_RETENTION` and `BACKUP_RETENTION` (how long logs and backups are kept: name your real
  periods). While they are empty, the pages show placeholders. A text entirely your own: `PAGES_DIR` with templates
  like `internal/httpsite/templates/*.tmpl`.
- **The agreement with your AI provider.** Anthropic, OpenAI and the others process data under their own terms:
  sign their data processing agreement (DPA) if your people are in the EU, and check whether they train models on
  your data. Transfers to the US are yours to cover too.
- **Deletion.** People delete their accounts themselves: Settings → «Удалить аккаунт и данные»; the server erases
  the diary, the photos and the sessions. The `/delete-account` page promises to carry out a request sent to
  `SUPPORT_CONTACT` within 30 days: that is you. Backups keep data until they are rotated.
- **Logs.** The server logs every call (method, result, user id, no content), and a client's address only with a
  wrong invite code (an IPv4 address or an IPv6 /56 network); Docker keeps the log until it is rotated (in the
  compose file: at most 5 × 10 MB per container). Caddy's access log is off.
- **The bot** asks no AI consent. If it runs, tell its people that their messages and photos go to the AI, in the
  greeting or an announcement, for example.

## 11. Your own fork of the app

The official app (bundle id and URL scheme `ru.siriusfrk.hvatit`) works with any server: a fork is only needed for
an app of your own in the stores, a URL scheme of your own, or a build that opens on your server.

- **The build's own server:** `HZ_SERVER=https://food.example.org` at build time (`app/mobile/build-ios.sh`,
  `build-android.sh`, the release scripts; `make desktop`, `make ios-sim`, `make android`, `make release-*` take it
  from `private/local.mk`). A build without `HZ_SERVER` starts with the choice of a server; the release scripts
  refuse to build without it (`HZ_ALLOW_NO_SERVER=1`: no server on purpose). Pick it before the first release and
  keep it: the ids of the Apple Health and Health Connect records of the people already using the app depend on it.
- **The identifier and the scheme.** `git grep -n -F ru.siriusfrk.hvatit` lists every place. What must change:
  - the bundle id: `app/mobile/ios/project.yml` (`PRODUCT_BUNDLE_IDENTIFIER` of the app and of the UI tests); the
    Android `applicationId`: `app/mobile/android/app/build.gradle.kts` (`namespace` and the Kotlin package
    `ru.siriusfrk.hvatit` may stay: they name code, and the JNI functions of `app/crates/hz-mobile` are bound to
    them);
  - the URL scheme: `URL_SCHEME` and `MOBILE_REDIRECT_URI` in `app/crates/hz-core/src/lib.rs`,
    `CFBundleURLSchemes` in `app/mobile/ios/Info.plist`, `callback_scheme` in `app/mobile/ios/Bridge/AuthOps.swift`,
    `android:scheme` in `app/mobile/android/app/src/main/AndroidManifest.xml`, `APP_SCHEME` in
    `app/mobile/android/app/src/main/kotlin/ru/siriusfrk/hvatit/Links.kt`;
  - the server: `DefaultAppScheme` and `DefaultBundleID` in `internal/httpsite/site.go` (the buttons of `/join` and
    `/link`, the `/.well-known` files), so a server image of your own as well; and the redirect URI of the OIDC
    client;
  - better too: the background task identifiers (`BGTaskSchedulerPermittedIdentifiers` in `Info.plist` and
    `BackgroundOps.swift`), the Keychain service (`SecureOps.swift`) and the Keystore alias (`SecureBridge.kt`), so
    the fork and the official app do not mix on one phone.
- **Signing and publishing**: your own Apple Developer Program and Google Play Console accounts, your own keys and
  secrets in your own repository: [docs/app/RELEASE.md](app/RELEASE.md) (Russian) walks through all of it.
  Universal Links and App Links on your server: `APPLE_TEAM_ID` and `ANDROID_CERT_SHA256`.
- **The name and the icon**: «Хватит жрать» in `app/mobile/ios/Info.plist` (`CFBundleDisplayName`) and
  `app/mobile/android/app/src/main/res/values/strings.xml` (`app_name`); the icons are in `app/icon`.

## 12. Kubernetes

Example manifests are in [deploy/kubernetes](../deploy/kubernetes): PostgreSQL, the server with its photo volume,
the optional bot, routes for the Gateway API (GRPCRoute and HTTPRoute) or an Ingress for Traefik. What the cluster
must provide: HTTP/2 to the pod over h2c (`appProtocol: kubernetes.io/h2c`), ALPN `h2` on the HTTPS listener, no
request timeout on gRPC, and a certificate from a public CA.

## 13. Troubleshooting

| Symptom | What to check |
|---|---|
| `docker compose up`: `set POSTGRES_PASSWORD in .env` | fill in `.env` (section 2) |
| `api` restarts, its log says `no AI model is configured` | an AI key, or `HZ_FAKE_AGENT=1` (section 5) |
| `api`: `OIDC_ISSUER is required` | `HZ_AUTH=local`, or the OIDC settings (section 4) |
| Caddy gets no certificate | the A/AAAA record points at the machine, ports 80 and 443 are open from outside: `docker compose logs caddy` |
| The app: «не отвечает» (does not answer) | the address and port; the proxy speaks HTTP/2 (`curl -sI --http2 https://…/healthz` → `HTTP/2 200`) |
| The app: not a «Хватит жрать» server | gRPC requests (`/hvatit.v1.*`) do not reach port 9090 |
| The app: unencrypted connection | `http://` is allowed for home addresses only (section 2) |
| «Приглашение не подошло» (invite refused) | the code was used, revoked or expired: make a new one; after ten wrong codes from one address within 15 minutes, wait 15 minutes |
| No drafts appear | `docker compose logs api` (model errors), the AI consent in the app, `AUTO_DRAFTS_PER_DAY` |

The server's log is JSON, one line per event: `docker compose logs -f api`. Report anything that looks like a
vulnerability as [SECURITY.md](../SECURITY.md) says; everything else goes to the issues.
