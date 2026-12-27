# «Хватит жрать» on Coolify

A Coolify 4.x stack (checked on 4.7.13): PostgreSQL 16 and the app's backend (`foodbot api`) behind Coolify's own
proxy, which gets the certificate and routes the app's gRPC and the web pages on one name. The step-by-step guide
is [docs/deploy-coolify.md](../../docs/deploy-coolify.md) ([English](../../docs/deploy-coolify.en.md)).

| File | What |
|---|---|
| `docker-compose.yml` | the stack to paste into New resource → Docker Compose: `api`, `postgres`, the one-off `photos-init`; Traefik labels that send `/hvatit.v1.*` to port 9090 over h2c (put your domain into their rule as `Host(…) && PathPrefix(…)`; the script does it). Also shaped as a Coolify service template (header comments) |
| `bot.yml` | the optional Telegram bot: append it to the end of the stack (`TELEGRAM_TOKEN` required) |
| `deploy-api.sh` | the same through Coolify's API: project, stack, variables (secrets locked), the proxy's read timeout, start, the first administrator's invite. `./deploy-api.sh --help` |

The version is one variable, `HVATIT_VERSION` (a tag of `ghcr.io/siriusfreak/hvatit-zhrat`): change it under
Environment Variables and press Restart (Deploy the first time).
