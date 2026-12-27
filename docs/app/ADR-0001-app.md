# ADR-0001. Приложение «Хватит жрать» (iOS/Android, Rust) вместо Telegram-бота

**Статус:** принято · 2026-12-26 (владелец: «сделай из него ios/android приложение на rust со свистоперделками…
Сделай, потом задавай вопросы»).
**Контекст:** бот `hvatit-zhrat` (Go, этот репозиторий) ведёт дневник питания в Telegram. Владелец хочет
приложение для телефонов: свой дизайн, вход через Keycloak, бэкенд остаётся на Go, связь по gRPC, интеграция
с Apple Health и Health Connect, напоминания, доступ к фотографиям с автоматической загрузкой и «цикл
построения того, что было съедено, по группам фотографий» — в идеале полностью автоматически: фото
приходят сами, человеку остаётся подтвердить. Telegram-часть потом удаляется, данные остаются; в Telegram
можно получить ключ для импорта. Ключи для подписи и публикации будут позже.

Прецедент — приложение `ll` владельца (Rust + gpui/gpui-mobile, Go-бэкенд, Keycloak PKCE). Его мобильная
часть никогда не собиралась (см. «Риски»), поэтому здесь она сделана заново и проверена сборкой.

## Решения

| # | Решение |
|---|---|
| A1 | Клиент — Rust: gpui 0.3.10 (`gpui-pre`) + gpui-component 0.8.1 + gpui-mobile (longbridge, ревизия `7548ebc4b2`), как `ll`. UI и вся логика (gRPC, вход, конвейер фото, синхронизация Health, планировщик напоминаний) — на Rust. Тонкие нативные мосты к API ОС: Swift на iOS (HealthKit, PhotoKit+Vision, ASWebAuthenticationSession, Keychain, UNUserNotificationCenter, BGTaskScheduler) и Kotlin на Android (Health Connect, MediaStore+ML Kit, Custom Tabs, Keystore, AlarmManager, WorkManager). Мосты — одна асинхронная функция «операция + JSON» (`app/mobile/BRIDGE.md`) |
| A2 | Бэкенд — тот же Go-бинарь: `foodbot` (бот, как раньше) и `foodbot api` (gRPC :9090 + HTTP :8080). Отдельный Deployment `foodbot-api` в k8s: бот остаётся одним потребителем getUpdates, API выкатывается независимо. Общая база Postgres и MinIO |
| A3 | Протокол — нативный gRPC (HTTP/2), пакет `hvatit.v1` в `proto/`. Go-код генерируется `buf` и коммитится (`gen/go`); Rust компилирует те же proto на сборке (tonic-prost-build + protox, без protoc) |
| A4 | Публичное имя `hvatit.siriusfrk.me`: свой listener на публичных Gateway, свой сертификат и ClientTrafficPolicy с ALPN `h2` (общие listener'ы публичного Envoy отдают только HTTP/1.1 из-за пересекающихся сертификатов). GRPCRoute (сервисы `hvatit.v1.*` → :9090) + HTTPRoute (страницы → :8080) на одном имени, BackendTrafficPolicy `requestTimeout: 0s` для потоков (пример — `deploy/kubernetes/routes-gateway.yaml`) |
| A5 | Вход — Keycloak realm `master`, публичный клиент `hvatit`, authorization code + PKCE S256, `offline_access` (вход живёт 30 дней простоя). iOS — `ASWebAuthenticationSession`, Android — Custom Tabs, редирект `ru.siriusfrk.hvatit:/oauth2/callback`; десктоп (разработка) — `http://127.0.0.1:33420/callback`. Сервер проверяет подпись (JWKS из Keycloak в кластере), `iss`, `aud ∋ hvatit`, `azp = hvatit` |
| A6 | Доступ решает база бэкенда, не роль Keycloak: Keycloak только удостоверяет личность. Новый аккаунт — `pending`; одобряет админ (в приложении или кнопкой в Telegram), либо сразу `approved`, если у токена realm-роль `hvatit`. Привязка ключом из Telegram даёт доступ Telegram-пользователя. Админ — привязан к id из `TELEGRAM_ADMIN_USERS` или realm-роль `hvatit-admin` |
| A7 | Идентичность: внутренний id пользователя остаётся `users.tg_user_id` (BIGINT). Аккаунты из приложения без Telegram получают отрицательные id (`-nextval('app_user_seq')`); таблица `accounts(sub → tg_user_id)`. После удаления Telegram колонку можно переименовать в `user_id` |
| A8 | Ключ импорта: команда бота `/app` (кнопка «📱 Приложение») выдаёт одноразовый код `XXXX-XXXX` (Crockford base32, 40 бит, 15 минут, хранится sha256) и ссылку `https://hvatit.siriusfrk.me/link?code=…`. В приложении «Импорт из Telegram» → `AccountService.LinkTelegram`. Данные, уже созданные в приложении, переносятся в дневник Telegram-пользователя после подтверждения |
| A9 | Черновики — в Postgres (`meal_drafts`), а не в памяти: много черновиков на человека, каждое исправление — новый прогон агента без ADK-сессии (снимок черновика + описания фото + все ключи фото). Воркеры (по умолчанию 2) берут черновики `FOR UPDATE SKIP LOCKED`, по одному на человека за раз; изменения публикуются через Postgres `NOTIFY hz_drafts` → `WatchDrafts` |
| A10 | Режим агента `Unattended` для фото из медиатеки: без `ask_user` и без инструментов, пишущих в дневник напрямую (`update/delete/move_meal_*`, `log_water`, `log_activity`); сомнения — в вопрос внутри черновика; новый инструмент `report_not_food`. Время приёма по умолчанию — время съёмки первого фото. Чеки по-прежнему сохраняются сразу (не калории), в инбоксе — карточка «Чек записан» с отменой |
| A11 | Автоматический цикл на телефоне: сканирование новых фото (iOS PhotoKit, Android MediaStore) → классификация на устройстве (iOS Vision `VNClassifyImageRequest`, Android ML Kit) → наружу уходят только еда, чеки и весы → группы по времени съёмки (разрыв ≤ 25 мин, группа ≤ 90 мин и ≤ 8 фото, «устоялась» через 20 мин тишины) → загрузка JPEG ≤ 2048 px → `SubmitPhotoGroup` → уведомление «Нашёл 2 приёма пищи — подтвердите». Запуски: при открытии приложения, iOS `BGAppRefreshTask`/`BGProcessingTask`, Android JobScheduler по content-URI + периодический WorkManager |
| A12 | «Полностью автоматически»: настройка `auto_confirm_hours` — уверенные черновики (высокая уверенность, без вопроса) сервер подтверждает сам через N часов. По умолчанию выключено |
| A13 | Android: два flavor'а. `play` — без `READ_MEDIA_IMAGES` (политика Google Play): Photo Picker, камера, «Поделиться». `auto` — полный доступ к фото и фоновый сканер (сайдлоад / limited distribution / Play с декларацией) |
| A14 | Health: приложение пишет приёмы пищи (iOS — корреляция `food`, Android — `NutritionRecord`) и воду; читает вес, тренировки, шаги и активную энергию. Идемпотентность — sync identifier `hvatit:meal:<id>` + версия = `change_seq` (одна последовательность на приёмы и воду, триггеры в Postgres, надгробия удалений). Тренировки из Health гасят долг банка (активная энергия × 0,85), шаги и активная энергия за день — только для показа |
| A15 | Напоминания — локальные уведомления, план на 48 часов пересчитывается на телефоне (Rust) при каждом открытии и фоновом запуске: приёмы пищи (пропускаются, если приём уже записан), вода по темпу, утреннее взвешивание, итог дня, черновики ждут подтверждения (с действием «Подтвердить все»). Серверные пуши (APNs/FCM) — после ключей: таблица устройств и `RegisterDevice` уже есть |
| A16 | Требования магазинов: согласие на отправку фото и текстов ИИ (Anthropic Claude) отдельным экраном (App Store 5.1.2(i)) — без него сервер не принимает фото; удаление аккаунта в приложении (5.1.1(v)) и страница `https://hvatit.siriusfrk.me/delete-account`; политика конфиденциальности `…/privacy`; `PrivacyInfo.xcprivacy`; UIScene-жизненный цикл (Xcode 27); targetSdk 36, 16 KB страницы. Вход через Google/Yandex на странице Keycloak требует варианта Sign in with Apple (4.8) — вопрос владельцу |
| A17 | Идентификаторы: bundle id / applicationId `ru.siriusfrk.hvatit`, URL-схема `ru.siriusfrk.hvatit`, имя «Хватит жрать» |
| A18 | Telegram-бот продолжает работать на старом коде (in-memory черновики), меняется только: `/app`, фильтр отрицательных id в рассылках и одобрении, общие миграции. Его удаление — отдельный шаг: удалить `internal/bot`, `internal/telegram`, таблицы маршрутизации ответов |

## Бэкенд

### Процессы и пакеты

```
cmd/foodbot            main: подкоманды `bot` (по умолчанию) и `api`
internal/rpc           gRPC-сервер: интерцепторы, по файлу на сервис (account.go, diary.go, capture.go, …)
internal/auth          проверка токенов Keycloak (из ll/backend/internal/auth)
internal/accounts      аккаунты, коды привязки, слияние данных, удаление аккаунта
internal/diary         черновики: сервис, воркеры, NOTIFY/LISTEN, автоподтверждение
internal/httpsite      HTTP :8080 — /healthz, /, /privacy, /support, /delete-account, /link, /.well-known/*
internal/photos        приём фото, проверка, масштабирование миниатюр (GetPhoto), LRU-кэш
internal/agent         + режим Unattended, PhotoTimes, DefaultEatenAt, VisionNotes, report_not_food
internal/store/postgres + новые таблицы и запросы (ниже)
gen/go/hvatit/v1       сгенерированный код (buf generate)
```

### Переменные режима `api`

| Переменная | По умолчанию | Что |
|---|---|---|
| `GRPC_ADDR` / `HTTP_ADDR` | `:9090` / `:8080` | слушать `[::]` (кластер только IPv6) |
| `HZ_AUTH` | `oidc` | `off` — локальная разработка: каждый вызов — пользователь `HZ_DEV_USER_ID` (по умолчанию -1, создаётся approved) |
| `OIDC_ISSUER` | — | обязательна при `HZ_AUTH=oidc` (с ADR-0002: без значения по умолчанию); у официального сервера — его Keycloak, realm `master` |
| `OIDC_CLIENT_ID` | `hvatit` | |
| `OIDC_JWKS_URL` | `$OIDC_ISSUER/protocol/openid-connect/certs` | в k8s — Keycloak внутри кластера |
| `OIDC_APPROVE_ROLE` / `OIDC_ADMIN_ROLE` | `hvatit` / `hvatit-admin` | |
| `PUBLIC_BASE_URL` | — | ссылки в боте и страницах (с ADR-0002 — без значения по умолчанию, обязательна там, где нужна) |
| `DRAFT_WORKERS` | `2` | |
| `AUTO_DRAFTS_PER_DAY` | `40` | на человека; сверх — `RESOURCE_EXHAUSTED` + `LIMIT` |
| `HZ_FAKE_AGENT` | — | `1`: детерминированные черновики без LLM (e2e, разработка) |
| `HZ_REFLECTION` | — | `1`: gRPC reflection (grpcurl) |
| `APPLE_TEAM_ID`, `ANDROID_CERT_SHA256` | — | для `/.well-known/*`, пока пусто — 404 |
| `TELEGRAM_TOKEN` | — | в `api` необязателен: уведомления админам о новых аккаунтах и анонсы |
| остальные | как у бота | `DATABASE_URL`, `MINIO_*`, `ANTHROPIC_API_KEY`, `CLAUDE_*`, `WHISPER_*`, `TAVILY_API_KEY`, `TELEGRAM_ADMIN_USERS` |

`config.Load` различает режимы: бот требует `TELEGRAM_TOKEN`, API — нет.

### Схема (добавления; тот же стиль inline DDL в `postgres.go`, под `pg_advisory_lock`, потому что бот и API стартуют одновременно)

```sql
SELECT pg_advisory_lock(7400210001);  -- весь migrate под одной блокировкой, unlock в конце

ALTER TABLE users ADD COLUMN IF NOT EXISTS ai_consent_at TIMESTAMPTZ;
ALTER TABLE users ADD COLUMN IF NOT EXISTS auto_confirm_hours INT NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN IF NOT EXISTS weight_from_health BOOLEAN NOT NULL DEFAULT FALSE;
CREATE SEQUENCE IF NOT EXISTS app_user_seq;          -- app-only users: tg_user_id = -nextval('app_user_seq')

CREATE TABLE IF NOT EXISTS accounts (
  sub TEXT PRIMARY KEY,
  issuer TEXT NOT NULL,
  tg_user_id BIGINT NOT NULL UNIQUE REFERENCES users(tg_user_id) ON DELETE CASCADE,
  username TEXT NOT NULL DEFAULT '', display_name TEXT NOT NULL DEFAULT '', email TEXT NOT NULL DEFAULT '',
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), last_seen_at TIMESTAMPTZ);

CREATE TABLE IF NOT EXISTS link_codes (
  code_hash BYTEA PRIMARY KEY,                       -- sha256 of the normalised code
  tg_user_id BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
  expires_at TIMESTAMPTZ NOT NULL, used_at TIMESTAMPTZ, used_by_sub TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW());
CREATE TABLE IF NOT EXISTS link_attempts (sub TEXT NOT NULL, at TIMESTAMPTZ NOT NULL DEFAULT NOW());
CREATE INDEX IF NOT EXISTS idx_link_attempts ON link_attempts (sub, at);

CREATE TABLE IF NOT EXISTS uploads (                 -- one row per photo the app uploaded
  id BIGSERIAL PRIMARY KEY,
  tg_user_id BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
  client_photo_id TEXT NOT NULL, sha256 TEXT NOT NULL, object_key TEXT NOT NULL,
  mime TEXT NOT NULL, width INT NOT NULL DEFAULT 0, height INT NOT NULL DEFAULT 0,
  taken_at TIMESTAMPTZ, origin TEXT NOT NULL DEFAULT '', hint TEXT NOT NULL DEFAULT '', labels TEXT NOT NULL DEFAULT '',
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (tg_user_id, client_photo_id));
CREATE INDEX IF NOT EXISTS idx_uploads_user_sha ON uploads (tg_user_id, sha256);
CREATE INDEX IF NOT EXISTS idx_uploads_key ON uploads (object_key);

CREATE TABLE IF NOT EXISTS meal_drafts (
  id BIGSERIAL PRIMARY KEY,
  tg_user_id BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
  client_group_id TEXT,
  origin TEXT NOT NULL,                              -- auto|camera|gallery|share|text|voice|edit
  hint TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL,                              -- queued|processing|ready|needs_answer|receipt|not_food|failed|confirmed|rejected
  version INT NOT NULL DEFAULT 1,
  inputs JSONB NOT NULL DEFAULT '[]'::jsonb,         -- [{kind: photos|text|answer|refine|amend|edit, text, image_keys, at}]
  image_keys JSONB NOT NULL DEFAULT '[]'::jsonb,     -- union over all inputs, capture order
  photo_times JSONB NOT NULL DEFAULT '[]'::jsonb,    -- RFC 3339, parallel to image_keys
  captured_from TIMESTAMPTZ, captured_to TIMESTAMPTZ,
  timezone TEXT NOT NULL DEFAULT '',
  caption TEXT NOT NULL DEFAULT '',
  vision_notes TEXT NOT NULL DEFAULT '',             -- analyze_images output, reused by re-runs
  entry JSONB,                                       -- domain.MealEntry incl. WaterML
  split_days INT NOT NULL DEFAULT 0,
  refinements JSONB NOT NULL DEFAULT '[]'::jsonb,
  question JSONB,                                    -- {text, options}
  confident BOOLEAN NOT NULL DEFAULT FALSE,
  receipt_id BIGINT REFERENCES receipts(id) ON DELETE SET NULL,
  edit_meal_id BIGINT REFERENCES meal_entries(id) ON DELETE SET NULL,
  agent_text TEXT NOT NULL DEFAULT '', status_line TEXT NOT NULL DEFAULT '', error TEXT NOT NULL DEFAULT '',
  thread JSONB NOT NULL DEFAULT '[]'::jsonb,         -- [{role, text, at}]
  meal_ids JSONB NOT NULL DEFAULT '[]'::jsonb,
  attempts INT NOT NULL DEFAULT 0,
  claimed_at TIMESTAMPTZ, worker TEXT NOT NULL DEFAULT '',
  ready_at TIMESTAMPTZ,                              -- for auto-confirm
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (tg_user_id, client_group_id));
CREATE INDEX IF NOT EXISTS idx_drafts_user_status ON meal_drafts (tg_user_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_drafts_queue ON meal_drafts (status, created_at) WHERE status IN ('queued','processing');

-- Health sync feed: one sequence for meals and water, bumped by triggers, tombstones for deletes.
CREATE SEQUENCE IF NOT EXISTS hz_sync_seq;
ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS change_seq BIGINT NOT NULL DEFAULT 0;
ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS change_seq BIGINT NOT NULL DEFAULT 0;
ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS source TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS external_id TEXT;
CREATE UNIQUE INDEX IF NOT EXISTS ux_water_ext ON water_entries (tg_user_id, source, external_id) WHERE external_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS sync_tombstones (
  seq BIGINT PRIMARY KEY DEFAULT nextval('hz_sync_seq'),
  kind TEXT NOT NULL,                                -- meal | water
  entity_id BIGINT NOT NULL, tg_user_id BIGINT NOT NULL,
  deleted_at TIMESTAMPTZ NOT NULL DEFAULT NOW());
CREATE INDEX IF NOT EXISTS idx_tomb_user_seq ON sync_tombstones (tg_user_id, seq);
CREATE INDEX IF NOT EXISTS idx_meal_user_seq ON meal_entries (tg_user_id, change_seq);
CREATE INDEX IF NOT EXISTS idx_water_user_seq ON water_entries (tg_user_id, change_seq);
-- plpgsql: hz_bump_seq() BEFORE INSERT OR UPDATE → NEW.change_seq := nextval('hz_sync_seq') (and updated_at for meals);
-- hz_tombstone() AFTER DELETE → INSERT INTO sync_tombstones(kind, entity_id, tg_user_id) VALUES (TG_ARGV[0], OLD.id, OLD.tg_user_id);
-- triggers on meal_entries ('meal') and water_entries ('water'); CREATE OR REPLACE FUNCTION + DROP TRIGGER IF EXISTS + CREATE TRIGGER.
-- Backfill once: UPDATE … SET change_seq = nextval('hz_sync_seq') WHERE change_seq = 0.

ALTER TABLE activity_entries ADD COLUMN IF NOT EXISTS source TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE activity_entries ADD COLUMN IF NOT EXISTS external_id TEXT;
ALTER TABLE activity_entries ADD COLUMN IF NOT EXISTS km NUMERIC(7,2) NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX IF NOT EXISTS ux_activity_ext ON activity_entries (tg_user_id, source, external_id) WHERE external_id IS NOT NULL;
ALTER TABLE day_adjustments ADD COLUMN IF NOT EXISTS activity_id BIGINT;   -- repayment rows of a workout (DeleteActivity gives them back)

CREATE TABLE IF NOT EXISTS weight_entries (
  id BIGSERIAL PRIMARY KEY,
  tg_user_id BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
  measured_at TIMESTAMPTZ NOT NULL, kg NUMERIC(5,1) NOT NULL,
  source TEXT NOT NULL DEFAULT 'manual', external_id TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW());
CREATE UNIQUE INDEX IF NOT EXISTS ux_weight_ext ON weight_entries (tg_user_id, source, external_id) WHERE external_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_weight_user_at ON weight_entries (tg_user_id, measured_at);

CREATE TABLE IF NOT EXISTS daily_activity (
  tg_user_id BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
  day DATE NOT NULL, source TEXT NOT NULL, steps INT NOT NULL DEFAULT 0, active_kcal INT NOT NULL DEFAULT 0,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY (tg_user_id, day, source));

CREATE TABLE IF NOT EXISTS devices (
  installation_id TEXT PRIMARY KEY,
  tg_user_id BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
  platform TEXT NOT NULL, push_token TEXT NOT NULL DEFAULT '', app_version TEXT NOT NULL DEFAULT '',
  device_model TEXT NOT NULL DEFAULT '', created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW());

CREATE TABLE IF NOT EXISTS announcements (
  id BIGSERIAL PRIMARY KEY, text TEXT NOT NULL, created_by BIGINT, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW());
```

Слияние (привязка ключом, `from` < 0 → `into` > 0) — одна транзакция: `FOR UPDATE` обеих строк users; перенести
`meal_entries`, `water_entries`, `activity_entries`, `receipts`, `receipt_items`, `uploads`, `meal_drafts`,
`weight_entries`, `daily_activity`, `devices`; удалить у `from` чеки-дубликаты `into` (та же сумма ±2 мин) и коллизии
`(source, external_id)`; `day_adjustments` `from` отбросить; `credited_kcal = 0` у перенесённых тренировок; профиль
и цели `into`, если заданы, иначе `from`; `accounts.tg_user_id = into`; удалить строку `from`; код — `used`.
Объекты MinIO не переносятся (ключи непрозрачны; права на `GetPhoto` дают строки `uploads` и префикс `meals/<id>/`).

Удаление аккаунта — транзакция: все строки пользователя во всех таблицах (у `day_adjustments`, `water_entries`,
`receipt_items` нет FK), затем объекты MinIO по ключам из `uploads`, `meal_entries.image_keys`, `receipts.image_keys`
(лучшее усилие, ошибки в лог). Для привязанного Telegram-пользователя удаляется и его дневник — приложение
предупреждает.

### Черновик: один ход (транспортно-нейтральный двойник `bot.process`)

1. Воркер берёт `queued` (нет другого `processing` у того же человека), ставит `processing`, `version+1`, `claimed_at`.
   Зависшие `processing` старше 15 минут возвращаются в `queued` (до 3 попыток, потом `failed`).
2. Картинки: первый ход фото-черновика — `objects.Get` всех ключей; последующие ходы — только новые фото, прежние
   идут текстом `VisionNotes`.
3. `agent.Process(ProcessInput{…, Images, ImageKeys: все, Draft: entry (для правок), Unattended: origin == auto,
   PhotoTimes, DefaultEatenAt: captured_from (или время текста), VisionNotes, Channel: app})`.
4. Результат: `Receipt` → `receipt`, фоном `EnrichReceipt`; `Proposed` → `entry` (ключи фото = объединение, время =
   по умолчанию, если человек не назвал другое), уточнения, деление, вопрос → `ready` (`confident` = высокая
   уверенность и нет вопроса); вопрос без предложения → `needs_answer`; `report_not_food` или пусто → `not_food`;
   ошибка → `failed`; правка сохранённого приёма → `ready` с `edit_meal_id`.
5. ADK-сессия удаляется сразу (продолжения нет).
6. Подтверждение — одна транзакция: статус `ready|needs_answer` и совпадение `version`; `splitMeal` или один приём;
   вода (`AddWaterAt`), `AppendThreadTurn`; правка — `UpdateMeal` целевого приёма; `confirmed` + `meal_ids`.
7. После каждого изменения — `NOTIFY hz_drafts, '<user_id>:<draft_id>'`.

Исправления в `internal/agent` (полезны и боту): ключи фото не теряются при предложении в позднем ходе; правка
`update_meal_entry` без времени не переносит приём на «сейчас»; канал `app` — промпт без кнопок и Telegram-HTML.

## Приложение (`app/`)

```
app/Cargo.toml          workspace (resolver 3, edition 2024), пины gpui как в ll
app/crates/hz-core      без gpui: gRPC-клиент (tonic), вход (PKCE), хранилище, конвейер фото, синхронизация Health,
                        планировщик напоминаний, фоновый запуск, трейты платформы, NativePlatform поверх BRIDGE.md
app/crates/hz-ui        gpui: дизайн-система (docs/app/DESIGN.md), иконки, состояние, экраны, навигация, метки e2e
app/crates/hz-desktop   macOS-оболочка для разработки и e2e (скрытое окно, клики по меткам, PNG каждого шага)
app/crates/hz-mobile    iOS (staticlib) / Android (cdylib): транспорт мостов (C ABI / JNI), точки входа
app/mobile/ios          XcodeGen, Swift: AppDelegate, SceneDelegate (встроенный gpui), мосты; Info.plist, entitlements,
                        PrivacyInfo.xcprivacy
app/mobile/android      Gradle (AGP 9.5), flavors play/auto, Java-помощники gpui-mobile, Kotlin-мосты
app/mobile/BRIDGE.md    контракт нативных операций
```

Сеть: один tokio-рантайм рядом с executor'ом gpui; каждый вызов — `rt.spawn` + отмена при drop; потоки → `futures`
mpsc. TLS — rustls (aws-lc) + webpki-roots (сертификат Let's Encrypt). Токен — интерцептор Bearer; на
`UNAUTHENTICATED` — одно обновление токена и повтор, затем экран входа.

Хранилище на телефоне: токены — Keychain / Android Keystore (`secure.*`), настройки и состояние синхронизации —
файлы JSON в каталоге данных приложения (очередь загрузок, курсор сканирования, сопоставление групп и черновиков,
курсор `ListChanges`, кэш последнего дня и инбокса для показа без сети).

## Риски и что проверено

- gpui-mobile молод: на iOS не передаются ассеты (`run_app` без `with_assets`), клавиатура не открывается сама,
  `url_launcher` на iOS 18+ ничего не делает, без UIScene приложение со SDK iOS 27 не запускается. Обход: свой
  SceneDelegate во встроенном режиме, `ASWebAuthenticationSession`, явный `show_keyboard`, патч ассетов.
- Фоновая работа на iOS оппортунистическая (≈ раз в несколько часов): основной запуск — при открытии.
- Google Play ограничивает `READ_MEDIA_IMAGES` — отсюда flavor `auto`.
- Из России официальный сервер и его страница входа без VPN недоступны — вопрос владельцу официального
  приложения (с ADR-0002 у людей в России есть и другой выход — свой сервер).

## Вопросы владельцу (после реализации)

Решения о публикации официального приложения (аккаунты разработчика, каналы раздачи, политика) принимает его
владелец; в этот документ они не входят.
