# Хватит жрать

**A food diary that fills itself in from the photos you already take.** An iOS and Android app written in Rust, a
Go backend you can run yourself, and an AI that turns photos of your plate into draft meals you only confirm.

*По-русски — [ниже](#по-русски).*

![Today, the drafts found in photos, a draft, charts and the calorie bank](docs/screenshots/app.jpg)

> The app speaks Russian (the name means "stop stuffing yourself", and that is the tone). An English interface is
> planned.

## What it is

You photograph your lunch as you always do. The phone finds the new food photos in your library by itself (it
decides on the device what is food, a receipt or a scale; selfies, screenshots and cats never leave it), groups
the photos of one meal, and sends them to the server. The server's AI recognises the dishes and drafts the entry:
dishes, grams, calories, protein, fat, carbohydrates and fibre, with a question when it is unsure ("all seven
syrniki, or five?"). A notification says what was found; you check the draft, correct it in words or by voice if
needed, and tap «Подтвердить». Or let confident drafts confirm themselves after a few hours.

One server is one diary service for its own people: a family, friends, a team. The app connects to any compatible
server; the official build starts on the author's, and the sign-in screen switches to yours.

## Features

- **The photo loop:** automatic scanning of the gallery (iOS PhotoKit and Vision, Android MediaStore and ML Kit),
  grouping by capture time, upload of only food, receipts and scales, drafts arriving live over a gRPC stream,
  «Подтвердить все» from the inbox or from the notification, optional auto-confirm.
- **Other ways in:** the camera, the photo picker, sharing from other apps, a meal in words ("buckwheat with a
  cutlet"), voice notes, repeating a meal.
- **Corrections in plain language:** "it was turkey, not chicken" re-runs the AI on the draft; refinement chips
  and answers to the AI's questions in one tap.
- **Receipts:** a store receipt (photo or PDF) goes into a purchase log, never into calories, and later tells the
  AI which bread was in that sandwich.
- **Targets and the calorie bank:** daily targets from height, weight, age, activity and goal; going over today is
  spread across the next days, a workout pays the debt back.
- **Water, weight, charts:** water by the glass, weight and its trend, calories and macros by week, month and year.
- **Apple Health and Health Connect:** meals and water written there, weight, workouts, steps and active energy
  read from there, idempotent sync.
- **Reminders that stay quiet** when everything is logged: meals, water by pace, the morning weigh-in, the day's
  summary, drafts waiting.
- **Privacy:** an explicit AI consent screen that names the AI provider and the server's operator, account deletion
  in the app, photos re-encoded without location metadata, no ads, no trackers.
- **Self-hosting:** one Docker Compose file, invites instead of passwords or any OpenID Connect provider, Claude or
  any OpenAI-compatible model (local ones included), photos on disk or in S3.
- **The Telegram bot** of the same diary, optional, with a key that moves a bot diary into the app.
- Light and dark themes; the layout follows the system's text size.

![Your own server: the server card, an invite, the consent screen, a new invite](docs/screenshots/selfhost.jpg)

## How it works

```
phone (Rust + gpui)                                     server (Go, `foodbot api`)
──────────────────                                      ──────────────────────────
new photos in the library
  → on-device classifier: food / receipt / scale
  → groups by capture time (≤ 25 min gaps,
    settled after 20 min of quiet)
  → JPEG ≤ 2048 px, no metadata          ── gRPC ──►    CaptureService.UploadPhoto, SubmitPhotoGroup
                                                          → a draft in PostgreSQL (queued)
                                                          → a worker claims it (FOR UPDATE SKIP LOCKED)
                                                          → the AI agent: vision tool, history, Open Food Facts,
                                                            receipts, optional web search
                                                          → ready / needs an answer / not food / receipt
  «Нашлось»: the draft, live              ◄── stream ──  CaptureService.WatchDrafts (Postgres NOTIFY)
  «Подтвердить» (or a correction)         ── gRPC ──►    ConfirmDraft → meals, water, Health sync feed
  Apple Health / Health Connect, reminders
```

## Architecture

| Part | What |
|---|---|
| `app/crates/hz-core` | the app's core without UI: gRPC client (tonic, rustls), sign-in (invites, OIDC with PKCE), the photo pipeline, Health sync, the reminder planner, storage, the platform traits |
| `app/crates/hz-ui` | the interface on [gpui](https://github.com/zed-industries/zed) and gpui-component: the «Кухонный стол» design system ([DESIGN.md](docs/app/DESIGN.md)), 40 screens, state |
| `app/crates/hz-mobile`, `app/mobile` | the iOS (Swift) and Android (Kotlin) shells on [gpui-mobile](https://github.com/longbridge/gpui-mobile): thin bridges to HealthKit, PhotoKit, Health Connect, MediaStore, notifications, the keychain ([BRIDGE.md](app/mobile/BRIDGE.md)) |
| `app/crates/hz-desktop` | a macOS shell for development: the phone layout in a window, a screen gallery, scripted end-to-end runs |
| `proto/hvatit/v1` | the gRPC contract (buf; Go code generated into `gen/go`, Rust compiles the same protos) |
| `cmd/foodbot`, `internal/` | the Go backend: `foodbot api` (gRPC :9090, web pages :8080, draft workers), `foodbot` (the Telegram bot), `foodbot invite` and `foodbot sessions` (the operator's commands) |
| `internal/agent` | the AI agent ([Google ADK](https://github.com/google/adk-go)) with tools: vision, diary history, Open Food Facts, receipts, web search |
| PostgreSQL 16 | everything: diaries, accounts, drafts, the queue (no broker) |
| photos | a directory or any S3-compatible bucket |

The decisions are recorded in [ADR-0001](docs/app/ADR-0001-app.md) (the app) and
[ADR-0002](docs/app/ADR-0002-selfhost-opensource.md) (self-hosting, open source), both in Russian.

## Run your own server

You need a Linux machine with Docker, a domain name pointing at it (or just your home network), and an AI key
(Anthropic, or any OpenAI-compatible server, or none at all to try it out).

```bash
git clone https://github.com/siriusfreak/hvatit-zhrat.git
cd hvatit-zhrat/deploy/compose
cp .env.example .env            # PUBLIC_BASE_URL, POSTGRES_PASSWORD, the AI key, who runs the server
docker compose up -d            # PostgreSQL, the backend, Caddy with HTTPS and HTTP/2
docker compose exec api foodbot invite --admin
```

In the app: «Сменить» next to the server on the sign-in screen, your address, «Проверить», «Подключиться», then
the invite code. The whole guide, with OpenID Connect providers (Keycloak, Authentik, Zitadel), AI models, storage,
backups and the operator's privacy duties: [docs/selfhost.en.md](docs/selfhost.en.md)
([русский](docs/selfhost.md)). Coolify: [docs/deploy-coolify.en.md](docs/deploy-coolify.en.md). Kubernetes examples:
[deploy/kubernetes](deploy/kubernetes).

## Building the apps

The toolchain is pinned in `app/rust-toolchain.toml` (rustup installs it). The desktop shell runs the real app in a
phone-sized window on macOS:

```bash
cd app
cargo run -p hz-desktop -- --mock                                   # the design's mock data, no server
cargo run -p hz-desktop -- --server http://localhost:9090           # against a local backend (h2c)
cargo run -p hz-desktop --features e2e -- --gallery /tmp/screens    # every screen as PNG
cargo test                                                          # hz-core, hz-ui, hz-desktop
```

The phones:

```bash
app/mobile/build-ios.sh sim                      # Xcode 27 and XcodeGen; simulator build, launch, screenshot
app/mobile/build-android.sh --flavor play        # JDK 17+, Android SDK with NDK 29, cargo-ndk
```

Signed store builds and their CI: [docs/app/RELEASE.md](docs/app/RELEASE.md). A fork with its own bundle id, URL
scheme and default server: [docs/selfhost.en.md](docs/selfhost.en.md#11-your-own-fork-of-the-app).

The backend:

```bash
make dev-up && make api          # PostgreSQL and MinIO in Docker; the API without login and without AI
make test-db                     # Go tests with a throwaway PostgreSQL
make proto                       # regenerate gen/go after editing proto/
```

## Status and roadmap

- The backend and the Telegram bot run in production at `hvatit.siriusfrk.me`. The app runs end to end on the iOS
  simulator, the Android emulator and the desktop shell against that server, and on the desktop shell against a
  self-hosted Compose stack. Store releases are being prepared.
- Next: the English interface, server push notifications (APNs, FCM), Universal Links and App Links for invite
  links, a published container image for every release (`ghcr.io/siriusfreak/hvatit-zhrat`).
- Questions and ideas: [GitHub issues](https://github.com/siriusfreak/hvatit-zhrat/issues).

Calories and macros are an AI estimate from a photo, not a lab analysis; this is a diary, not a medical device.

## Contributing

Bug reports, ideas and pull requests are welcome: [CONTRIBUTING.md](CONTRIBUTING.md). Security problems privately:
[SECURITY.md](SECURITY.md). Everyone follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

[MIT](LICENSE). Fonts, icons and libraries keep their own licences: [NOTICE](NOTICE).

---

## По-русски

**Дневник питания, который заполняется сам — из тех фото еды, что вы и так снимаете.** Приложение для iOS и Android
на Rust, сервер на Go, который можно развернуть у себя, и ИИ, который превращает фото тарелки в черновик приёма
пищи: человеку остаётся подтвердить.

![Тёмная тема](docs/screenshots/dark.jpg)

### Как это работает

Телефон сам находит новые фото еды в галерее: что на снимке — еда, чек или весы, решается на устройстве, остальные
фото (селфи, скриншоты, котики) телефон не покидают. Снимки одного приёма собираются в группу и уходят на сервер,
ИИ на сервере распознаёт блюда и собирает черновик — блюда, граммы, калории, белки, жиры, углеводы и клетчатку, а
если сомневается, задаёт вопрос («все семь сырников или пять?»). Уведомление говорит, что нашлось; черновик
проверяют, при необходимости поправляют словами или голосом и нажимают «Подтвердить» — или включают
автоподтверждение уверенных черновиков.

Ещё: еда словами и голосом, чеки в журнал покупок (в калории не идут, но подсказывают ИИ, какой был хлеб), нормы
по росту, весу, возрасту и цели, «банк» калорий (перебор раскладывается на следующие дни, тренировка гасит долг),
вода, вес и графики, Apple Health и Health Connect, напоминания, которые молчат, когда всё записано, светлая и
тёмная тема.

### Свой сервер

Один сервер — один дневник для своих: семьи, друзей, команды. Приложение подключается к любому совместимому
серверу; официальная сборка открывается на сервере автора, а на экране входа можно выбрать свой.

```bash
git clone https://github.com/siriusfreak/hvatit-zhrat.git
cd hvatit-zhrat/deploy/compose
cp .env.example .env            # адрес, пароль базы, ключ ИИ, кто ведёт сервер
docker compose up -d            # PostgreSQL, сервер, Caddy с HTTPS и HTTP/2
docker compose exec api foodbot invite --admin
```

В приложении: «Сменить» рядом с сервером на экране входа → адрес → «Проверить» → «Подключиться» → код
приглашения. Вход по приглашениям или через любой OpenID Connect (Keycloak, Authentik, Zitadel), ИИ — Claude или
любая OpenAI-совместимая модель, в том числе своя, фото — на диске или в S3. Всё подробно, вместе с резервными
копиями и обязанностями оператора: [docs/selfhost.md](docs/selfhost.md). Coolify —
[docs/deploy-coolify.md](docs/deploy-coolify.md). Kubernetes — [deploy/kubernetes](deploy/kubernetes).

### Telegram-бот

Тот же дневник в Telegram (необязательно). Он понимает альбомы и серии фото как один приём, голосовые (через
Whisper), чеки (фото и PDF) и Open Food Facts для упакованных продуктов.

| Команда | Что делает |
|---|---|
| `/start`, `/help` | приветствие |
| `/profile 2200 150 70 250` | дневные цели (ккал, белки, жиры, углеводы) |
| `/today`, `/week` | сводки |
| `/receipts` | покупки из чеков за месяц |
| `/bank` | норма на ближайшие дни, пока действуют переносы, и чем закрыть долг движением |
| `/burn 12 км ходьба` | отработать долг активностью (без аргументов — кнопками) |
| `/undo` | удалить последний приём |
| `/done`, `/cancel` | закрыть или отменить текущее окно фото |
| `/whoami` | свой Telegram user_id |
| `/app`, `/приложение` | ключ, который переносит дневник в приложение (15 минут, один раз) |
| `/announce` | (админ) объявление всем, с предпросмотром |
| `/users` | (админ) кто пользуется и сколько — только счётчики |

### Разработка

Решения — в [ADR-0001](docs/app/ADR-0001-app.md) и [ADR-0002](docs/app/ADR-0002-selfhost-opensource.md), дизайн —
[DESIGN.md](docs/app/DESIGN.md), контракт — `proto/hvatit/v1`, все переменные —
[configs/.env.example](configs/.env.example), сборка и выпуск приложений — [docs/app/RELEASE.md](docs/app/RELEASE.md).
Как помочь — [CONTRIBUTING.md](CONTRIBUTING.md), уязвимости — приватно, по [SECURITY.md](SECURITY.md).

Калории и БЖУ — оценка ИИ по фото, а не лабораторный анализ: это дневник, а не медицинское изделие.

Лицензия — [MIT](LICENSE); шрифты, иконки и библиотеки — со своими лицензиями, список в [NOTICE](NOTICE).
