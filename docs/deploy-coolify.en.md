# «Хватит жрать» on Coolify

*Русский: [deploy-coolify.md](deploy-coolify.md).*

[Coolify](https://coolify.io) is a control panel for your own server: it runs apps from Docker Compose, gets Let's
Encrypt certificates by itself, shows logs and makes backups. This is how to put the «Хватит жрать» server on it
with the mouse (sections 1–8) or with one command through its API (section 15). The general parts (sign-in modes,
AI, photos, the operator's duties) are in [selfhost.en.md](selfhost.en.md); this document links there instead of
repeating them.

- [1. What you get](#1-what-you-get)
- [2. Requirements](#2-requirements)
- [3. Installing Coolify](#3-installing-coolify)
- [4. The stack in Coolify](#4-the-stack-in-coolify)
- [5. The proxy's timeout](#5-the-proxys-timeout)
- [6. Start and check](#6-start-and-check)
- [7. The first administrator](#7-the-first-administrator)
- [8. The app and people](#8-the-app-and-people)
- [9. Backups](#9-backups)
- [10. Updates and rollback](#10-updates-and-rollback)
- [11. Logs](#11-logs)
- [12. Signing in with OpenID Connect](#12-signing-in-with-openid-connect)
- [13. The Telegram bot](#13-the-telegram-bot)
- [14. Photos in S3](#14-photos-in-s3)
- [15. Through the API: deploy-api.sh](#15-through-the-api-deploy-apish)
- [16. Troubleshooting](#16-troubleshooting)
- [17. Security](#17-security)
- [18. Removing the stack](#18-removing-the-stack)

## 1. What you get

One Coolify stack from [deploy/coolify/docker-compose.yml](../deploy/coolify/docker-compose.yml):

| Component | What it does |
|---|---|
| `api` | the app's server (`foodbot api`): gRPC for the app on port 9090, the web pages on 8080 (start page, `/privacy`, invites, `/healthz`), the background workers that turn photos into draft meals |
| `postgres` | PostgreSQL 16, volume `hvatit-postgres`; Coolify generates its user and password |
| `photos-init` | a one-off: hands the photo directory to the program's user and exits |

Photos live on the volume `hvatit-photos` (or in an S3 bucket, section 14). Only Coolify's proxy (Traefik) faces
the internet: one name, `https://food.example.org`, for the pages and for gRPC. The Telegram bot is optional
(section 13).

## 2. Requirements

- **A server with a public IP address**: Linux (Ubuntu or Debian LTS), x86-64 or arm64, 2 cores, 4 GB of memory and
  20 GB of disk or more. Coolify itself needs 2 cores and 2 GB; the «Хватит жрать» server adds little. Photos take
  about 1 GB per person per year.
- **A name**: a domain or subdomain with an A record (and AAAA with IPv6) pointing to this server. Below it is
  `food.example.org`.
- **Ports 80 and 443 open** (TCP, and 443/UDP for HTTP/3): Let's Encrypt checks the name through port 80.
- **Coolify 4.x**. This document was checked on 4.7.13.
- **AI**: an Anthropic (Claude) key or an OpenAI-compatible server (OpenAI, OpenRouter, vLLM, Ollama), see
  [selfhost.en.md, section 5](selfhost.en.md#5-ai). To just look around, start without AI: `HZ_FAKE_AGENT=1`.
- **The app** on a phone, from the App Store or Google Play.

## 3. Installing Coolify

With Coolify already in place, go to section 4. On a fresh server, as root:

```bash
curl -fsSL https://cdn.coollabs.io/coolify/install.sh | bash
```

The script installs Docker, an SSH server and Coolify. Right after it, open `http://<server IP>:8000` and create
the administrator account: until it exists, anyone can register.

**Ports.** In the provider's firewall (not `ufw`: Docker's ports bypass its rules):

| Port | Open to |
|---|---|
| 80, 443, 443/UDP | everyone: the sites and the app |
| 22 | you: SSH |
| 8000, 6001, 6002 | you only: Coolify's panel, its realtime channel and its terminal. Better: give the panel a name with HTTPS (**Settings → General** → URL) and close 8000 |
| 8080 | nobody: Traefik's dashboard, which the proxy container publishes on the server |

Keep a copy of `/data/coolify/source/.env` elsewhere: it holds `APP_KEY`, without which Coolify's database cannot be
decrypted after a restore.

## 4. The stack in Coolify

1. **Projects → New project**: a name, for example `hvatit`. A new project has the environment `production`; open it.
2. **New resource** → in the Applications section the card **Docker Compose** ("Deploy a multi-container application
   using a Docker Compose file, without a Git repository"; called "Docker Compose Empty" in older versions). With
   several servers or networks Coolify asks where (Select a server, Select a destination).
3. Paste the whole of [deploy/coolify/docker-compose.yml](../deploy/coolify/docker-compose.yml) into **Docker Compose
   file**. In it, replace the line

   ```yaml
         - 'traefik.http.routers.hvatit-grpc.rule=PathPrefix(`/hvatit.v1.`)'
   ```

   with one that names your domain:

   ```yaml
         - 'traefik.http.routers.hvatit-grpc.rule=Host(`food.example.org`) && PathPrefix(`/hvatit.v1.`)'
   ```

   Without the name, the app's API also answers on every other site of this server. Press **Create service**.
4. **Domains** (the stack's menu on the left) → the row of the `api` component → in Domain settings: Protocol
   `https`, the name `food.example.org`, port `8080` (or empty: the stack already tells Coolify about 8080) →
   **Save**. Coolify may have filled in a generated name like `http://api-….sslip.io`: replace it with yours. Keep
   one name only: `PUBLIC_BASE_URL`, the address in invite links, is made from it. If the component is not listed,
   **Add domain**, Service application `api`.
5. **Environment Variables**. Coolify has already made `SERVICE_USER_POSTGRES` and `SERVICE_PASSWORD_POSTGRES`:
   leave them alone. Fill in:

   | Variable | What |
   |---|---|
   | `ANTHROPIC_API_KEY` | the Claude key. Or instead `LLM_PROVIDER=openai`, `OPENAI_BASE_URL`, `OPENAI_API_KEY`, `OPENAI_MODEL` (and, if needed, `OPENAI_VISION_MODEL`, `OPENAI_PROVIDER_NAME`). Or `HZ_FAKE_AGENT=1` for a trial. Without one of them `api` does not start |
   | `SITE_OPERATOR_NAME` | who is responsible for people's data, e.g. "Jane Doe" ([selfhost.en.md, section 10](selfhost.en.md#10-the-operator-and-peoples-data)) |
   | `SUPPORT_CONTACT` | an e-mail address or a page for questions and data deletion |
   | `DATA_LOCATION` | the server's country, e.g. "Germany" |

   Optional: `INSTANCE_NAME` (the server's name on the sign-in screen), `LOG_RETENTION` and `BACKUP_RETENTION`
   (periods for the privacy policy; Docker logs on Coolify are at most 3 × 10 MB per container), `TAVILY_API_KEY` (web
   search), `WHISPER_*` (voice messages), `CLAUDE_*` (other models). Leave the rest as they are: `HZ_AUTH=local`
   (invites), `STORAGE_BACKEND=fs` (photos on the volume), `HVATIT_VERSION` (the server's version). The full list and
   what each one means: [configs/.env.example](../configs/.env.example). A setting that the stack does not list (for
   example `OIDC_SCOPES`) can be added with **Add**: Coolify hands every variable of the stack to its containers.

   **Lock the secrets**: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `TAVILY_API_KEY`, `WHISPER_API_KEY`, `S3_*_KEY`,
   `TELEGRAM_TOKEN`: **Lock** on the variable → confirm. A locked value is never shown again, neither in the panel nor
   in the API; it can be replaced, not unlocked.

## 5. The proxy's timeout

By default Coolify's Traefik cuts a request whose body takes longer than 60 seconds to arrive, with HTTP 504. A 3–8 MB
photo from a phone on a weak mobile link is exactly such a request. Raise the timeout to 300 seconds. This is a
setting of the server, not of the stack: it applies to every site on the server, and restarting the proxy
interrupts all of them for up to 40 seconds. Do it now, before people use it, or at a quiet time.

1. **Servers** → your server → **Proxy** → **Configuration**.
2. In the configuration file, in the `command:` list of `traefik`, after the line
   `- '--entrypoints.https.address=:443'` add a line with the same indent:

   ```yaml
         - '--entrypoints.https.transport.respondingTimeouts.readTimeout=300s'
   ```

3. **Save changes** → "Your configuration changed, please restart the proxy." appears → **Restart Proxy** →
   confirm.

Why 300 and not 0 (no limit): the server enforces its own deadlines on request bodies (up to 3 minutes for large
uploads), and the server's other sites keep their protection against slow clients. **Reset configuration** on the
same page restores Coolify's default and drops this line.

## 6. Start and check

**Deploy** (at the top of the stack's page). Coolify pulls the images and starts `postgres`, `photos-init`, `api`.
Within a minute the stack is Running with the health check Healthy. For the first seconds after every start the site
answers 503: the proxy waits until `api` passes its health check.

Once the stack runs, that button is **Restart** (in a wide window **Restart current version**). It is the one to
press after every change of variables or of the compose file: Coolify reads the configuration again, pulls a new
image first (if it cannot, the old containers keep running), then recreates the stack. The site is down for about
10 seconds.

From any computer:

```bash
curl -sI --http2 https://food.example.org/healthz      # HTTP/2 200
```

In a browser: `https://food.example.org` is the start page, `https://food.example.org/privacy` the policy with your
operator details.

gRPC, from a checkout of the repository, with [grpcurl](https://github.com/fullstorydev/grpcurl):

```bash
git clone https://github.com/siriusfreak/hvatit-zhrat.git && cd hvatit-zhrat
grpcurl -import-path proto -proto hvatit/v1/account.proto \
  food.example.org:443 hvatit.v1.AuthService/GetServerInfo
```

The answer has the server's version, name and sign-in mode. `unexpected content-type "text/plain…"` means gRPC
reached the pages instead of port 9090 (section 16).

## 7. The first administrator

With `HZ_AUTH=local` people get in with one-time invites ([selfhost.en.md, section 3](selfhost.en.md#3-the-first-administrator-and-invites)).
The operator makes the first one:

1. **Terminal** (the stack's menu) → "Choose a container to start a session" → `api`.
2. Type:

   ```bash
   foodbot invite --admin --ttl 1h
   ```

It prints a code `XXXX-XXXX-XXXX` and a link `https://food.example.org/join#code=…`. The code is the way into an
administrator account: use it at once (section 8), do not forward it or leave it in screenshots. It works once and
for one hour (`--ttl`, up to `720h`; 7 days without it); if it may have leaked, revoke it in the app and make a new
one. The terminal is the better way: it leaves nothing in Coolify.

Without the terminal (your Coolify role has none): **Scheduled Tasks** → **Add task** → Name `invite`, Schedule
`0 0 1 1 *`, Command `foodbot invite --admin --ttl 1h`, Container `api` → save → open the task → **Execute now** →
the output is in its list of executions. Delete the task afterwards. Its output with the code is readable by everyone
who can edit the stack and by API tokens with `read:sensitive`, and it stays in Coolify's database even after the
task is deleted. So redeem the code at once: a redeemed code is spent.

## 8. The app and people

1. In the app, on the sign-in screen: «Сервер: … · Сменить» (change).
2. «Свой сервер» (own server): `food.example.org` (or paste the whole invite link) → «Проверить» (check): a card
   with the server's name, sign-in mode and operator.
3. «Подключиться» (connect) → «Войти по приглашению» (sign in with an invite) → the code and a name.

Or open the link `https://food.example.org/join#code=…` on a phone with the app: server and code are filled in.

The administrator invites everyone else from the app: Settings → «Админ: люди и объявления» → «Пригласить». Details:
[selfhost.en.md, sections 3 and 9](selfhost.en.md#9-connecting-the-app).

## 9. Backups

Back up the database and the photos. The passwords are in Coolify (its database and `/data/coolify/source/.env`).

- **Database.** **Backups** (the stack's menu) → **Add backup** → **Database backup** → Database `postgres`,
  Frequency, e.g. `0 3 * * *` → save. Coolify runs `pg_dump` into `/data/coolify/backups/` on the server and, with an
  S3 storage set, copies it there (storages: **Integrations → Storage**). The same page sets how many copies to keep,
  and has **Back up now** and **Import backup** for a restore.
- **Photos** (`STORAGE_BACKEND=fs`). **Backups** → **Add backup** → **Storage backup** → Backup target: the volume
  `hvatit-photos`, Frequency → save. The list shows the volume twice, under Api and under Photos Init: it is the
  same volume, either will do. This is an archive of the volume (`.tar.gz` in `/data/coolify/backups/volumes/`);
  its S3 copy works the same way.

Backups belong on another machine (S3), and a restore is worth trying in advance. Keep them as long as
`BACKUP_RETENTION` says.

Coolify does not encrypt these copies: the dumps and archives are people's diaries, photos and health data in plain
form. Use a private bucket with server-side encryption, give it an access key of its own that only Coolify uses, and
let only administrators read `/data/coolify/backups/` on the server.

## 10. Updates and rollback

First a fresh database backup: **Backups** → the database row → **Back up now**. The database schema is upgraded by
the new version when it starts, and never downgraded.

1. **Environment Variables** → `HVATIT_VERSION` → the new tag (listed under the repository's Releases and on the image
   `ghcr.io/siriusfreak/hvatit-zhrat`) → save. `HVATIT_IMAGE` (a fork or another registry) is a repository without
   a tag here, unlike in `deploy/compose`: `ghcr.io/<owner>/hvatit-zhrat`, not `…:1.2.0`.
2. **Restart** (section 6).

Coolify recreates the whole stack, PostgreSQL included: for about 10 seconds the app sees "server unavailable" and
then reconnects by itself. Device sessions, the diary and the photos stay. Coolify gives each container 30 seconds to
stop; a draft meal the server was still making then is made again later.

Check that the new version runs: `GetServerInfo` (section 6) shows the new tag as `serverVersion`. If it still shows
the old one, Coolify could not pull the image (a mistyped tag) and kept the old containers: see the last deployment's
log of the stack.

**Rollback**: the previous tag in `HVATIT_VERSION` → **Restart**. If the new version has already upgraded the schema,
the old one may not work with it: restore the backup made before the update first (**Import backup**), then the old
tag.

A new major PostgreSQL version (16 → 17) does not open the old database files: dump, new volume, restore
([selfhost.en.md, section 8](selfhost.en.md#8-backups-and-upgrades)). Do not change the stack's `postgres:16-alpine`
without that.

## 11. Logs

**Runtime Logs** in the stack's menu, one block per container (`api`, `postgres`, …): live, searchable, exportable. The server's log is
JSON, one line per event; diary contents never go into it. Docker keeps up to 3 × 10 MB per container (a setting of
Coolify's installer).

## 12. Signing in with OpenID Connect

With Keycloak, Authentik or Zitadel at hand, people can sign in through it instead of invites. The client in the
provider is public, with PKCE, redirect `ru.siriusfrk.hvatit:/oauth2/callback`; step by step for each provider:
[selfhost.en.md, section 4](selfhost.en.md#4-signing-in-with-openid-connect). In **Environment Variables**:

```bash
HZ_AUTH=oidc
OIDC_ISSUER=https://id.example.org/realms/<realm>    # Authentik: …/application/o/<slug>/, Zitadel: https://<instance>
OIDC_CLIENT_ID=hvatit
OIDC_ROLES_CLAIM=realm_access.roles                  # Authentik: groups, Zitadel: urn:zitadel:iam:org:project:roles
OIDC_AUDIENCE=                                       # Zitadel: the client id or the project id
```

Then **Restart**. New accounts wait for an administrator's approval unless the token carries the role
`OIDC_APPROVE_ROLE` (default `hvatit`); `OIDC_ADMIN_ROLE` (`hvatit-admin`) makes an administrator.

## 13. The Telegram bot

The bot keeps the same diary in Telegram and gives out the key that imports a diary into the app
([selfhost.en.md, section 7](selfhost.en.md#7-the-telegram-bot-and-diary-import)).

1. **General** (the stack's menu) → **Edit Compose file** → append [deploy/coolify/bot.yml](../deploy/coolify/bot.yml)
   to the end of the file as it is, with its two-space indent (`services:` is the file's only section, so its end is
   the end of the file) → **Save changes**.
2. **Environment Variables**: `TELEGRAM_TOKEN` (from @BotFather; lock it), `TELEGRAM_ADMIN_USERS` (the Telegram ids of
   the bot's administrators), `TELEGRAM_BOT_USERNAME` (without @).
3. **Restart**.

The bot needs a real AI model and there is always one per token. While `TELEGRAM_TOKEN` is empty, Coolify does not
start the stack: its menu offers only a greyed «Deploy (missing required env vars)», and a start through the API
ends with `required variable TELEGRAM_TOKEN is missing a value` (the running containers stay as they are). The bot
has no health check, so the health of a stack with the bot shows Not configured (status `running:unknown` in the
API); that is expected.

Removing the bot: delete its block in **Edit Compose file** → **Save changes**; then the component `bot` is still
listed in the stack: open it → **Delete** (type its name, Bot) → **Restart**.

## 14. Photos in S3

For a bucket instead of the volume (AWS S3, Backblaze B2, Garage, MinIO), in **Environment Variables**:

```bash
STORAGE_BACKEND=s3
S3_ENDPOINT=https://s3.eu-central-1.amazonaws.com   # or host:port
S3_ACCESS_KEY=…                                     # lock it
S3_SECRET_KEY=…                                     # lock it
S3_BUCKET=hvatit                                    # the server creates it if the key may
S3_REGION=eu-central-1
```

Then **Restart**. Photos already on the volume do not move by themselves: stop the stack, copy the volume's files into
the bucket (`rclone`, `mc mirror`; the object keys are the same), then start it. A plain-HTTP or self-signed MinIO also
needs `S3_USE_SSL=false` or `S3_INSECURE_TLS=true`.

The volume `hvatit-photos` stays and `photos-init` still prepares it. It can simply stay, empty. To remove it once
everything is in the bucket, in this order (Coolify refuses otherwise):

1. **Backups** → delete the Storage backup of `hvatit-photos`, if there is one.
2. **General** → **Edit Compose file**: remove the line `- 'hvatit-photos:/data'` of `api` (and of `bot`), the whole
   service `photos-init`, and the `photos-init:` entries under `depends_on` → **Save changes** → **Restart**.
3. **Persistent Storage** → the volume → **Delete**; tick deleting the Docker volume if its files should go too.

## 15. Through the API: deploy-api.sh

[deploy/coolify/deploy-api.sh](../deploy/coolify/deploy-api.sh) does sections 4–7 in one command: the project and
environment (found or created), the stack from the same `docker-compose.yml`, the domain, the variables (secrets
locked), optionally the proxy's timeout, the start, waiting until the stack is healthy, and the first
administrator's invite. It needs bash, curl, jq and base64 (Linux or macOS).

1. In Coolify: **Settings → Advanced** → API and MCP → **API access**: Enabled; in **Allowed IPs** the address you
   run it from.
2. **Keys & Tokens → API Tokens → New token**: a Description, permission Root (or Read, Read sensitive data, Write,
   Deploy and Delete), Resources: All resources in the team → **Create token**. The token is shown once. Without
   Delete the script cannot remove its task with the invite; a token limited to projects cannot see the server.
3. The settings go into a file with mode 600 in your home directory, outside the checkout (the same names as in
   section 4):

   ```bash
   install -m 600 /dev/null ~/hvatit.env
   $EDITOR ~/hvatit.env     # ANTHROPIC_API_KEY=…, SITE_OPERATOR_NAME=…, SUPPORT_CONTACT=…, DATA_LOCATION=…
   ```

4. Run it from a checkout of the repository:

   ```bash
   git clone https://github.com/siriusfreak/hvatit-zhrat.git
   cd hvatit-zhrat/deploy/coolify
   export COOLIFY_URL=https://coolify.example.org DOMAIN=food.example.org
   read -rs COOLIFY_TOKEN && export COOLIFY_TOKEN     # paste the token, Enter: it stays out of the history
   ./deploy-api.sh --env-file ~/hvatit.env --proxy-timeout ask --admin-invite ~/hvatit-invite.txt
   ```

The script puts your domain into the gRPC rule itself (section 4, step 3). If it says "Coolify has not started the
stack", the deployment failed before any container ran (an image that cannot be pulled, a missing variable): open
**Projects** → the project → the stack → its last deployment's log, fix the cause, press **Deploy**, then make the
invite as in section 7. Or delete the stack (section 18) and run the script again: it refuses a name that exists.

Useful options (`--help` lists all): `--project`/`--project-uuid`, `--environment`, `--server-uuid` (with several
servers), `--name` (the stack's name), `--bot`, `--version TAG`, `--cert-resolver none` (no Let's Encrypt: for tests or
your own certificates), `--proxy-timeout yes|no|ask`, `--no-start`. The script prints no secrets and passes none on a
command line; the invite goes only into the given file (mode 600). Afterwards turn the API off (**API access**:
Disabled) or keep it to your own address.

The script only creates a stack: it stops if one of that name exists, and Coolify refuses a domain another resource
already has (HTTP 409). An update through the API is two calls, the same as section 10 (`<uuid>`: the stack's, from
the script's output or its URL in Coolify):

```bash
auth() { printf 'Authorization: Bearer %s\n' "$COOLIFY_TOKEN"; }   # the token stays off the command line
curl -sS -X PATCH -H @<(auth) -H 'Content-Type: application/json' \
  -d '{"key":"HVATIT_VERSION","value":"1.2.0","is_literal":true}' "$COOLIFY_URL/api/v1/services/<uuid>/envs"
curl -sS -X POST -H @<(auth) "$COOLIFY_URL/api/v1/services/<uuid>/restart"
```

`1.2.0` stands for a real release tag. The restart only answers "queued"; check that the new version runs (from the
checkout):

```bash
grpcurl -import-path ../../proto -proto hvatit/v1/account.proto \
  food.example.org:443 hvatit.v1.AuthService/GetServerInfo    # serverVersion: the new tag
```

If it shows the old version, the image could not be pulled: see the stack's last deployment log in Coolify.

## 16. Troubleshooting

| What you see | What to check |
|---|---|
| The app: «это не сервер «Хватит жрать»» (not a «Хватит жрать» server), grpcurl: `unexpected content-type "text/plain"` | gRPC reaches the pages (8080). `api` needs all the labels `traefik.http.routers.hvatit-grpc.*` of the file, with `priority=1000`: without it Coolify's rule is longer and wins. Was the stack pasted only partly? **Edit Compose file** |
| Photos from a phone on a slow link never arrive: the app says «Нет связи — догружу, когда появится» (no connection, will upload later) and tries again in vain; gRPC `UNAVAILABLE`, HTTP 504 after exactly 60 seconds | the proxy's timeout (section 5) |
| The site answers 503, the app says the server is unavailable (gRPC `UNAVAILABLE`) | `api` has not passed its health check yet or keeps failing: **Runtime Logs**, the `api` block |
| The stack stays Exited after **Deploy**, Runtime Logs are empty; deploy-api.sh: "Coolify has not started the stack" | the deployment failed before any container ran: the stack's last deployment log (an image or tag that cannot be pulled, a missing variable). Fix it → **Deploy**; then section 7 |
| After an update `GetServerInfo` still shows the old version | the new tag could not be pulled, the old containers kept running: the last deployment log, the tag in `HVATIT_VERSION` |
| `api` log: `no AI model is configured` / `LLM_PROVIDER=anthropic needs ANTHROPIC_API_KEY` | an AI key or `HZ_FAKE_AGENT=1` (section 4) |
| `api` log: `OIDC_ISSUER is required` | `HZ_AUTH=local` or the OIDC settings (section 12) |
| `api` says `permission denied` about `/data/photos` | `photos-init` did not run: it must be in the stack, `api` waits for it to finish |
| The browser shows the certificate "TRAEFIK DEFAULT CERT" | Let's Encrypt issued nothing: the A/AAAA record, port 80 from outside, `https://` in the domain; **Servers → server → Proxy → Logs** |
| The app: the certificate is not trusted | the same: the app trusts public certificate authorities only |
| Invite links point to `sslip.io` or to `:8080` | your name, and only that one, under **Domains** of `api`; then **Restart** (the address is taken at start) |
| The startup log is full of `The "…" variable is not set. Defaulting to a blank string.` | expected: these are the stack's optional settings left empty |
| A second «Хватит жрать» stack on the same server mixes up gRPC | see below |

**A second stack on one server** (say, staging next to production). Traefik's router names are shared by the whole
server. In the second stack rename `hvatit-grpc` in every label (for example to `hvatit-staging-grpc`), bind the rule
to its own name (section 4, step 3) and give it a higher priority:

```yaml
      - 'traefik.http.routers.hvatit-staging-grpc.rule=Host(`staging.example.org`) && PathPrefix(`/hvatit.v1.`)'
      - traefik.http.routers.hvatit-staging-grpc.priority=1100
      - traefik.http.routers.hvatit-staging-grpc.entrypoints=https
      - traefik.http.routers.hvatit-staging-grpc.tls=true
      - traefik.http.routers.hvatit-staging-grpc.service=hvatit-staging-grpc
      - traefik.http.services.hvatit-staging-grpc.loadbalancer.server.port=9090
      - traefik.http.services.hvatit-staging-grpc.loadbalancer.server.scheme=h2c
```

**Caddy instead of Traefik as the proxy** (Servers → Proxy): Traefik labels do nothing there. Replace the eight
`traefik.*` lines with the two commented `caddy_0.*` lines of the stack file. Caddy does not need the timeout of
section 5.

## 17. Security

- **Every variable of the stack reaches every one of its containers.** Coolify 4.7 hands the stack's `.env` to each
  container, so `postgres` and `photos-init` see the AI key too. Do not add unrelated services to this stack.
- **Locked variables** are hidden in the panel and the API, but on the server they are plain text in
  `/data/coolify/services/<uuid>/.env`: SSH access to the server is access to every key.
- **An invite code is a way in.** It shows in the terminal and in a task's output. A task's output stays in Coolify's
  database even after the task is deleted, so prefer the terminal, make codes with `--ttl 1h` and redeem them at once
  (a redeemed code is spent); revoke a leaked code in the app («Люди» → «Отозвать»).
- **Coolify's API** is off by default: keep it so, or restrict **Allowed IPs**. A `root` token is the key to the whole
  server: revoke it after the script (**Keys & Tokens → API Tokens** → Revoke).
- **Coolify's panel** (8000, 6001, 6002) must not be open to the world (section 3); give the administrator two-factor
  sign-in.
- **Keep `/data/coolify/source/.env`** off the server: without `APP_KEY` a backup of Coolify cannot be decrypted.
- **Deleting the stack keeps its backups** unless you tick deleting them too (section 18): the database dumps and
  photo archives stay in `/data/coolify/backups/` on the server (and in S3). When you shut a «Хватит жрать» server
  down for good, delete them too: they hold people's data.
- How the server treats people's data and what is left to the operator: [selfhost.en.md, section 10](selfhost.en.md#10-the-operator-and-peoples-data).

## 18. Removing the stack

For a test run, a failed first start or a server shut down for good:

1. The stack → **Danger Zone** → **Delete service**. In the dialog tick the volumes, the connected networks, the
   configuration files and the Docker cleanup; tick the backups too if they should go (when the server is shut down
   for good). Type the stack's name, confirm. The containers, the volumes `hvatit-postgres` and `hvatit-photos` (the
   database and the photos) and `/data/coolify/services/<uuid>/` on the server are gone.
2. The project, if it is empty now: **Projects** → the project → **Settings** → **Delete project**.

Through the API (`auth` as in section 15; add `&delete_backups=true` to remove the backups as well):

```bash
curl -sS -X DELETE -H @<(auth) \
  "$COOLIFY_URL/api/v1/services/<uuid>?delete_volumes=true&delete_configurations=true&docker_cleanup=true&delete_connected_networks=true"
curl -sS -X DELETE -H @<(auth) "$COOLIFY_URL/api/v1/projects/<project uuid>"
```
