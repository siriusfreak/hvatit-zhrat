# «Хватит жрать» with Docker Compose

One machine runs everything: PostgreSQL, the app's backend (`foodbot api`), Caddy in front of it with HTTPS and
HTTP/2, the photos on a volume. The Telegram bot and an S3 bucket are optional profiles. The full guide
(sign-in providers, AI models, backups, the app) is [docs/selfhost.md](../../docs/selfhost.md)
([English](../../docs/selfhost.en.md)).

| File | What |
|---|---|
| `docker-compose.yml` | the services: `postgres`, `api`, `caddy`; `bot` (profile `telegram`), `minio` (profile `s3`) |
| `Caddyfile` | one name for both: the app's gRPC (`/hvatit.v1.*`) over h2c to the API's port 9090, the pages to 8080 |
| `.env.example` | every setting, documented; copy it to `.env` |

## Quick start

You need Docker with Compose v2, a machine with ports 80 and 443 reachable from the internet, and a DNS name
pointing at it (an A or AAAA record). For a server in the home network only, see «Only at home» below.

```bash
git clone https://github.com/siriusfreak/hvatit-zhrat.git
cd hvatit-zhrat/deploy/compose
cp .env.example .env && chmod 600 .env
```

Edit `.env`:

- `PUBLIC_BASE_URL=https://food.example.org`: your name;
- `POSTGRES_PASSWORD=`: the output of `openssl rand -hex 24`;
- the AI: `ANTHROPIC_API_KEY=…`, or `OPENAI_MODEL`, `OPENAI_API_KEY` and `OPENAI_BASE_URL` for any
  OpenAI-compatible server. To try the setup out first, `HZ_FAKE_AGENT=1` makes drafts without any AI;
- who runs the server, for the privacy page and the consent screen: `SITE_OPERATOR_NAME`, `SUPPORT_CONTACT`,
  `DATA_LOCATION`.

Start it and make the first administrator's invite:

```bash
docker compose up -d                              # builds the image from this checkout, then starts
docker compose ps                                 # api "healthy" after a few seconds
docker compose exec api foodbot invite --admin    # prints a code XXXX-XXXX-XXXX and a join link
```

Open `https://food.example.org` in a browser: the start page of your server. In the app, on the sign-in screen,
tap «Сменить» next to the server, type `food.example.org`, «Проверить», «Подключиться», then «Войти по
приглашению» with the code (or open the join link on the phone). Invite the others from the app: Settings →
«Админ: люди и объявления» → «Пригласить».

## Only at home

Without a public name, serve plain HTTP in the home network:

```bash
PUBLIC_BASE_URL=http://192.168.1.10      # this machine's address in the home network (or http://hvatit.lan)
```

Caddy then listens on port 80 only and speaks HTTP/2 without TLS (h2c), which the app needs for gRPC. The app
accepts `http://` only for home addresses (private ranges, `localhost`, names ending in `.lan`, `.local`,
`.home.arpa`, `.internal`, names without a dot) and shows a warning: photos and the session go unencrypted over
your Wi-Fi. The app trusts only public certificates, so `tls internal` or a self-signed certificate does not
help; HTTPS at home needs a real domain and Caddy's DNS challenge (a Caddy build with your DNS provider's module).

## Options

```bash
COMPOSE_PROFILES=telegram          # in .env: the bot too (TELEGRAM_TOKEN, TELEGRAM_ADMIN_USERS, TELEGRAM_BOT_USERNAME)
COMPOSE_PROFILES=s3                # the photos in a bundled MinIO: STORAGE_BACKEND=s3, S3_SECRET_KEY (8+ characters)
HVATIT_IMAGE=ghcr.io/siriusfreak/hvatit-zhrat:<version>   # the published image instead of a local build,
HVATIT_PULL_POLICY=missing                                # with this
```

A bucket elsewhere (AWS S3, Backblaze B2, Garage, your MinIO): `STORAGE_BACKEND=s3`, `S3_ENDPOINT=https://…`,
the keys, no profile.

## Everyday commands

```bash
docker compose logs -f api                              # the server's log (JSON)
docker compose exec api foodbot invite --name "Мама"    # an invite from the command line
docker compose exec api foodbot sessions                # who is signed in where
docker compose exec api foodbot sessions --user -2 --revoke-all    # sign someone out everywhere
docker compose exec api foodbot invite --for-user -2    # a new login into an existing account (a lost phone)
git pull && docker compose up -d                        # an upgrade: rebuild and restart; migrations run on start
docker compose exec -T postgres pg_dump -U hvatit -d hvatit -Fc > hvatit-$(date +%F).dump   # a database backup
```

Backups of the photos, restores and upgrades of PostgreSQL itself: [docs/selfhost.md](../../docs/selfhost.md).
