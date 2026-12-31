# ADR-0006. Сообщить о проблеме (из настроек и встряхиванием) и первый тур по приложению

**Статус:** принято · 2026-12-29 (просьба владельца: открыт публичный бета-тест — TestFlight и закрытый тест Google
Play — для людей из бота). Контракт (proto) сделан в этом изменении, сервер и приложение — следующие шаги (§12).
**Дополняет:** [ADR-0001](ADR-0001-app.md) (админка S35/S36, удаление аккаунта, очередь записей),
[ADR-0002](ADR-0002-selfhost-opensource.md) (никаких умолчаний владельца; Telegram необязателен),
[ADR-0003](ADR-0003-i18n.md) (каждая строка — ru и en), [BRIDGE.md](../../app/mobile/BRIDGE.md) (новые операции и событие).
**Контракт:** новый `proto/hvatit/v1/feedback.proto` (`FeedbackService` и сообщения), `admin.proto` (три RPC),
`account.proto` (`GetServerInfoResponse.feedback = 15`). `buf lint` и `buf breaking` против прежней версии — чисто,
Go сгенерирован `make proto`, Rust (`hz-core`, `hz-ui`) собирается без правок.

**Номера экранов.** Задача называла S45–S47, но S45 уже занят («Сколько выпил», ADR-0005 в DESIGN.md). Здесь и в
DESIGN.md: **S46** — лист «Сообщить о проблеме» (S46b — вопрос после встряхивания), **S47** — админ: отзывы (S47b —
отзыв), **S48** — тур.

## Контекст

1. Бета открыта для людей из бота. Сейчас о проблеме можно сказать только мимо приложения: написать владельцу в
   Telegram или по `contact` / `support_url` из `GetServerInfo`. Человек не знает, что приложить, админ не знает версию,
   телефон, сервер и что было в журнале.
2. Админ уже получает в Telegram уведомления о новых аккаунтах (`AppHooks.NotifyAdminsNewAccount`); на самостоятельном
   сервере без бота админ видит только экраны админки (ADR-0002 O8).
3. Онбординг (S03–S12) настраивает доступы и норму, но не объясняет, как жить с приложением: что фото находятся сами,
   что черновик правится кнопками и словами, что есть свои ёмкости, где лента дня и история, куда жаловаться. Старые
   пользователи бота пришли в приложение после обновления и онбординг не увидят вовсе.

## Решения

| # | Решение |
|---|---|
| F1 | **Отзыв** — строка `feedback` человека: вид (ошибка / идея / другое), текст (обязателен), диагностика (JSONB, видна человеку до отправки, можно убрать), снимок экрана (необязателен, загрузка в те же `uploads` и хранилище фото), откуда открыт, статус для админа. Удаляется с аккаунтом, переезжает при слиянии с Telegram |
| F2 | **Один вызов** `FeedbackService.SubmitFeedback`: снимок едет байтами в самом запросе, а не через `UploadPhoto` — тому нужно согласие на ИИ (`beginAI`), а отзыв к ИИ не идёт никогда. Идемпотентно по `client_feedback_id`: приложение ставит отзыв в очередь записей и отправит без сети |
| F3 | Только одобренные аккаунты (как все сервисы, кроме `AccountService`). Ждущим и закрытым — экран S02 уже даёт контакт поддержки; так без бота на сервере нельзя завалить админа отзывами с любого Google-входа |
| F4 | **Лимиты:** текст 1..4000 знаков; ≤ 10 отзывов за 24 часа на человека; диагностика ≤ 64 КБ (лишние строки журнала сервер срезает и прибавляет к `log_dropped`); снимок ≤ 2 МБ, JPEG/PNG, ≤ 4096 px по длинной стороне; запрос целиком ≤ 2 МБ + 128 КБ (`bigRequests`) |
| F5 | **Диагностика собирается на телефоне и вычищается дважды** (на телефоне и на сервере): нет токенов, кодов, e-mail, строк запросов URL, данных фото, текстов приёмов пищи (§3). Человек видит в листе ровно то, что уйдёт |
| F6 | **Снимок экрана рисует само приложение**: тот же корневой вид gpui в невидимом окне `gpui_mobile::offscreen` (фича `offscreen`) в момент вызова — до того, как лист или вопрос появились. Не вышло — системный снимок через мост `app.screenshot` (Android `PixelCopy`, iOS `drawHierarchy`). Ни того ни другого — без снимка (§4) |
| F7 | **Встряхивание:** iOS — системный жест (подкласс `UIWindow` с `motionEnded(.motionShake)`; уважает «Встряхивание для отмены» в Универсальном доступе), Android — акселерометр только на переднем плане (§5). Выключается в настройках (по умолчанию включено); встряхивание сначала спрашивает (S46b), а не открывает лист сразу |
| F8 | **Админ** видит отзывы в приложении: S47 (список, фильтр по статусу, бейдж новых), S47b (текст, снимок, диагностика, статус). Ответ человеку — не в v1 (§7.3) |
| F9 | **Telegram** — только если у сервера есть токен бота **и** `TELEGRAM_ADMIN_USERS` (ADR-0002): сообщение каждому админу с текстом и подписью, снимок — фото с подписью, кнопки «Видел» / «Готово». Иначе ничего не шлётся, отзыв ждёт в S47 |
| F10 | `GetServerInfoResponse.feedback` (поле 15) говорит, что сервис есть. Старый сервер — «Сообщить о проблеме» открывает контакт поддержки, встряхивание не слушается, строки админки нет (§10) |
| T1 | **Тур** — 5 полноэкранных карточек (S48) в стиле дизайна: картинки нарисованы векторами из наших же компонентов (тарелка, черновик, кнопки воды), без новых растров. «Пропустить» / «Дальше» / «Готово» |
| T2 | Показывается **после онбординга** и **один раз существующим** после обновления — по номеру версии тура `TOUR_VERSION = 1`, хранится на устройстве (`Settings.tour_seen`). Новая версия тура (существенно новые карточки) поднимает номер — и тур покажется снова |
| T3 | Карточки зависят от сервера: без `water_containers` карточка воды без ёмкостей, без `feedback` последняя карточка ведёт к контакту поддержки. «Показать тур снова» — в настройках |
| T4 | На сервер тур не пишет ничего: это объяснение жестов этого устройства (встряхивание), второй телефон покажет тур ещё раз — это дёшево и даже полезно |

## 1. Модель данных

### 1.1 Таблица (`internal/store/postgres/schema_app.go`, только идемпотентные `IF NOT EXISTS`)

```sql
CREATE TABLE IF NOT EXISTS feedback (
    id                 BIGSERIAL PRIMARY KEY,
    tg_user_id         BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
    client_feedback_id TEXT NOT NULL,
    kind               TEXT NOT NULL DEFAULT 'other',   -- bug | idea | other
    source             TEXT NOT NULL DEFAULT '',        -- settings | shake | ''
    text               TEXT NOT NULL,                   -- 1..4000 рун после trim
    diagnostics        JSONB,                           -- protojson FeedbackDiagnostics; NULL = человек убрал
    screenshot_key     TEXT,                            -- uploads.object_key (hint 'feedback'); NULL = без снимка
    screenshot_w       INT NOT NULL DEFAULT 0,
    screenshot_h       INT NOT NULL DEFAULT 0,
    status             TEXT NOT NULL DEFAULT 'new',     -- new | seen | done
    status_at          TIMESTAMPTZ,
    status_by          BIGINT,                          -- tg_user_id админа; без FK: админ может удалить себя
    created_at         TIMESTAMPTZ,                     -- с устройства (нажал «Отправить»)
    received_at        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (tg_user_id, client_feedback_id)
);
CREATE INDEX IF NOT EXISTS idx_feedback_list ON feedback (id DESC);
CREATE INDEX IF NOT EXISTS idx_feedback_new ON feedback (id) WHERE status = 'new';
CREATE INDEX IF NOT EXISTS idx_feedback_user_day ON feedback (tg_user_id, received_at);
```

- **Снимок** — обычная строка `uploads` автора с `hint = 'feedback'` и `origin = ''`, объект в том же хранилище
  (`photos.Upload`: проверка формата и размера, `sha256`, ширина/высота). Его ключ уже попадает в список фото
  `DeleteAccount` (первая строка объединения — `uploads`), так что объект удаляется вместе с аккаунтом без новой
  логики. Строка `uploads` с этим `hint` нигде не всплывает: черновики берут загрузки только по ключам, которые
  прислало приложение. Сервер не перекодирует снимок; `GetFeedbackScreenshot` отдаёт его через `GetPhotoPart` от имени
  автора (как миниатюры, JPEG по `max_edge`).
- **Удаление аккаунта:** каскад + строка `{"feedback", DELETE FROM feedback WHERE tg_user_id = $1}` в `steps` перед
  `uploads` (ради отчёта). Отзывы — данные человека, как его дневник; админ не может их «оставить себе».
- **Слияние с Telegram** (`accounts.go`): `UPDATE feedback SET tg_user_id = $2 WHERE tg_user_id = $1` после строки
  «uploads»; столкновение `client_feedback_id` (UUID с обеих сторон, практически невозможно) снимается, как у ёмкостей:
  `|| '-moved'`.
- **Срок хранения:** до удаления аккаунта. Отзывы в `done` старше 180 дней сервер чистит раз в сутки (снимок — через
  `ReleaseUpload`: `Store.ReleaseContainerPhoto`, обобщённый на любую загрузку); срок — `FEEDBACK_RETENTION_DAYS` (0 = не чистить), он же строкой на странице
  `/privacy` рядом с `LOG_RETENTION`.

### 1.2 Правила записи

| Поле | Правило |
|---|---|
| `client_feedback_id` | непустой, ≤ 64 знаков, `[0-9A-Za-z-]` (UUID); иначе `INVALID_ARGUMENT` |
| `text` | trim; пусто — `INVALID_ARGUMENT` «Напиши, что случилось» / «Tell what happened»; > 4000 рун — «Не длиннее 4000 знаков» / «4000 characters at most» |
| `kind` | `UNSPECIFIED` → `other` |
| `diagnostics` | protojson ≤ 64 КБ; строки журнала сверх 200 и сверх 300 знаков срезаются (`log_dropped += n`), всё ещё раз чистится серверным `scrub` (§3.3) |
| `screenshot` | пусто — без снимка; `screenshot_mime` не `image/jpeg`/`image/png` или не декодируется — `INVALID_ARGUMENT` «Снимок экрана не открылся — убери его и отправь ещё раз»; > 2 МБ — `RESOURCE_EXHAUSTED` + `REASON_LIMIT` |
| лимит | > 10 строк автора за 24 часа (`received_at`) — `RESOURCE_EXHAUSTED` + `REASON_LIMIT` «Уже 10 сообщений за сутки — остальное завтра, или напиши <contact>» / «10 reports in a day already — the rest tomorrow, or write to <contact>» (без контакта — без хвоста). Повтор того же `client_feedback_id` лимит не тратит |
| повтор | тот же `client_feedback_id` — `duplicate = true`, тот же `feedback_id`, ни записи, ни уведомления |
| порядок | снимок сохраняется **до** строки; хранилище недоступно — `UNAVAILABLE` + `REASON_STORAGE_UNAVAILABLE`, строки нет, приложение повторит из очереди. Строка не вставилась после снимка — снимок отпускается (`ReleaseUpload`, §1.1), лучшее усилие |

## 2. RPC

| RPC | Кто | Что делает | Ошибки |
|---|---|---|---|
| `FeedbackService.SubmitFeedback` | одобренный | §1.2; после коммита — уведомление в Telegram в фоне (§6), ответ его не ждёт | §1.2; ждущий / закрытый — `PERMISSION_DENIED` + `PENDING_APPROVAL` / `BLOCKED` (гейт, не в `openMethods`) |
| `AdminService.ListFeedback` | админ | новые сверху, фильтр по статусам, страницы по `before_id`; `new_count` — все новые, без фильтра | не админ — `PERMISSION_DENIED` |
| `AdminService.SetFeedbackStatus` | админ | любой переход, `status_at`, `status_by`; ответ — отзыв и `new_count` | неизвестный id — `NOT_FOUND`; `UNSPECIFIED` — `INVALID_ARGUMENT` |
| `AdminService.GetFeedbackScreenshot` | админ | JPEG по `max_edge` (кэш миниатюр — тот же `photos`) | нет снимка или отзыва — `NOT_FOUND`; хранилище — `UNAVAILABLE` + `STORAGE_UNAVAILABLE` |

- Реализация: `internal/rpc/feedback.go` (`feedbackServer`, регистрация в `grpcserver.go`),
  `internal/store/postgres/feedback.go`, `internal/feedback` (проверки, `scrub`, текст уведомления) — тесты без
  Postgres на правила и вычистку, `make test-db` на лимит, идемпотентность, удаление и слияние.
- `admission.go`: `bigRequests[FeedbackService_SubmitFeedback_FullMethodName] = feedbackRequestCap` (2 МБ + 128 КБ) и
  ветка в `requestCap` для `*hzv1.SubmitFeedbackRequest`. `MaxRecvMsgSize` не меняется (меньше фото).
- `GetServerInfoResponse.feedback = true` и `apiRevision = 4` (`authsvc.go`) — в том же изменении, что и реализация,
  не раньше. В `/privacy` (httpsite) — абзац «Сообщения о проблемах» (что приложено, кто видит, сколько хранится).

## 3. Диагностика и приватность

### 3.1 Что прикладывается (`FeedbackDiagnostics`)

Версия и сборка, платформа и версия ОС, модель телефона, flavor (Android), язык интерфейса и системы, часовой пояс
устройства, адрес сервера (схема + хост + порт, без пути с данными, логина и запроса), номер аккаунта (`Me.user_id`),
ревизия API приложения, маршрут экрана без id (`/inbox/draft/:id`), есть ли связь, длина очереди записей и загрузок,
время последнего удачного вызова, последние ≤ 200 строк журнала приложения (§3.2) и сколько выброшено.

**Никогда:** токены и куки, `installation_id`, push-токен, e-mail, имя, Telegram-ник (сервер знает автора по токену и
показывает админу его имя сам), содержимое черновиков, приёмов, чеков, воды и веса, подписи к фото, распознанный
голос, пути и метаданные фото галереи, список приложений, координаты.

### 3.2 Журнал на телефоне (`hz-core::diag`)

- Кольцо в памяти на 400 строк + файл `logs/recent.log` в каталоге данных (≤ 256 КБ, два файла по кругу): ошибки
  прошлого запуска тоже попадают в отчёт. Пишет его тот же `log`-логгер `hz-mobile` (`ios/logging.rs`,
  `android/logging.rs`) и десктопа — вторым приёмником, после фильтра `quiet()` (шумные крейты дают только warn/error).
- В кольцо идут: свои крейты (`hz_core`, `hz_ui`, `hz_mobile`) от `info`, чужие — от `warn`; паники — `error` с местом,
  без сообщения пользователя.
- `forget_person` (выход) и удаление аккаунта стирают кольцо и файл: журнал одного человека не уходит в отчёт другого.
- **Правило для кода:** в журнал не пишутся тексты людей и ответы ИИ (это уже так: `quiet()` глушит ввод
  gpui-mobile). Вычистка — страховка, а не разрешение.

### 3.3 Вычистка (`hz-core::diag::scrub`, и та же в Go `internal/feedback/scrub.go`, общие золотые примеры)

Строка проходит по порядку; что сработало — заменяется меткой, не выбрасывается:

| Что | Замена |
|---|---|
| `Bearer …`, JWT `eyJ…\.…\.…`, ключи API `sk-<вид>-…`, заголовки `authorization`, `cookie`, `set-cookie`, `x-api-key` | `<token>` |
| ключи `token`, `secret`, `password`, `passwd`, `key`, `api_key`, `session` и составленные из них (`refresh_token`, `offline_token`, `refreshToken`, `client_secret`, `session_id`, `sessionId`, `x-api-key`) со значением (`=`, `:`, JSON); `code` и `state` — только с `=` или строкой JSON, чтобы `code: Unavailable` из gRPC остался | `<name>=<redacted>` |
| строка запроса и фрагмент URL (`?…`, `#…`) | `?<redacted>` |
| коды импорта и приглашений (`XXXX-XXXX`, `XXXX-XXXX-XXXX` из `[A-Z0-9]`) | `<code>` |
| e-mail | `<email>` |
| base64 / hex длиннее 32 знаков (данные фото, ключи, хеши) | `<blob n>` |
| пути к файлам фото и аудио (`…/*.jpg`, `.heic`, `.png`, `.m4a`) | `<file>` |
| текст в кавычках `"…"`, `«…»`, `'…'` длиннее 12 знаков (так в журнал попадают названия блюд и подписи) | `«…» (n)` |
| строка длиннее 300 знаков | обрезка + `…` |

После вычистки строка, где больше половины — метки, выбрасывается (`log_dropped`).

Обе реализации — одни и те же регулярные выражения (Rust — крейт `regex` с ASCII-`\b` и `\s`, как в Go) и одни и те
же два файла золотых примеров, которые читают тесты обеих сторон. На проводе приложение держит диагностику в 96 КБ
(старые строки журнала уходят первыми, `log_dropped`), сервер принимает отзыв до 2 МБ снимка + 256 КБ; отказ по
размеру — `RESOURCE_EXHAUSTED` с `REASON_LIMIT`, и очередь отдаёт такой отзыв человеку, а не повторяет его.

### 3.4 Снимок экрана

Снимок — выбор человека: он виден превью в листе, по умолчанию приложен, если удалось сделать, и убирается одной
кнопкой. На нём может быть дневник (это и нужно, чтобы понять проблему) — лист говорит об этом прямо (§9, S46). Его
видят только админы этого сервера, к ИИ он не попадает, удаляется с аккаунтом.

## 4. Снимок экрана по платформам

1. **Своими силами (iOS, Android):** `hz-ui::feedback::capture(window, cx)` в момент вызова (кнопка в настройках —
   снимок экрана **под** настройками, т. е. последнего экрана до них; встряхивание — текущего экрана, до вопроса
   S46b). Открывает `gpui_mobile::offscreen::OffscreenWindow` размера окна и с его `scale_factor`, корнем — тот же
   `Entity` корневого вида (сущности живут вне окна, состояние прокрутки — в общих `ScrollHandle`), рисует один кадр в
   асинхронной задаче (`render`, не изнутри `update`), закрывает окно. Без листов, тостов и курсора; ширина
   выравнивается до 1080 px по короткой стороне, JPEG 0,8 (`image`, фича `jpeg`) — обычно 150–400 КБ. Включается
   фичей `offscreen` у `gpui-mobile` в `hz-mobile` (тот же патч `gpui-pre-wgpu`, что уже в `Cargo.toml`).
2. **Запасной путь — системный снимок:** операция моста `app.screenshot` (§5.3): Android — `PixelCopy.request(window,
   bitmap)` (API 26+, видит поверхность wgpu), iOS — `UIGraphicsImageRenderer` + `view.drawHierarchy(in:
   afterScreenUpdates: false)` у окна gpui (Metal-слой рисуется, если `framebufferOnly = false`; пустой кадр — снимка
   нет). Срабатывает, если первый путь вернул ошибку или пустое изображение (все пиксели одного цвета).
3. **Десктоп** (разработка): `cx.capture_screenshot` есть только в тестовой сборке gpui — снимка нет, лист без блока.
4. Снимок держится в памяти до закрытия листа; в очереди записей — файл в кэше, удаляется после ответа сервера.

## 5. Встряхивание и мост

### 5.1 iOS

`SceneDelegate` создаёт `HZWindow: UIWindow` вместо `UIWindow`; его `motionEnded(_:with:)` при `.motionShake` шлёт
событие `{"type": "shake"}`. Жест системный: iOS отдаёт его по цепочке ответчиков, если вид gpui его не забрал, и не
отдаёт, если человек выключил «Встряхивание для отмены» (Универсальный доступ → Касание) — это его выбор, и S32
пишет об этом подписью. Разрешений не нужно. Пока включено «Встряхнуть, чтобы сообщить» = выкл (`app.shake`
`enabled: false`), событие не шлётся.

### 5.2 Android

`MainActivity`: `SensorManager` + `TYPE_ACCELEROMETER`, `SENSOR_DELAY_UI`, регистрация в `onResume` и снятие в
`onPause` (никогда в фоне), только пока включено. Алгоритм — как Square seismic: окно 0,5 с; отсчёт «ускоряется», если
`x² + y² + z² > 13²` (м/с²)²; встряхивание — когда в окне ≥ 4 отсчёта за ≥ 0,25 с и ≥ 3/4 из них ускоряются; потом
пауза 3 с. Разрешение не нужно (не `HIGH_SAMPLING_RATE_SENSORS`). Нет датчика — `app.shake` отвечает `unavailable`,
строка в настройках скрыта.

### 5.3 Контракт моста (в BRIDGE.md в том же изменении, что и реализация)

| op | args | result |
|---|---|---|
| `app.shake` | `{"enabled": bool}` | `{"supported": bool}` — включить/выключить распознавание; ядро шлёт его при старте и при смене настройки. Старая нативная сторона — `invalid_args`/`not_found`: встряхивание считается недоступным |
| `app.screenshot` | `{"max_edge": 2048, "quality": 0.8}` | `{"path": "<cache .jpg>", "width": …, "height": …}` — системный снимок окна приложения (§4.2); ошибки `unavailable` (нет пути или пустой кадр) |

Событие: `shake` (без полей) — телефон встряхнули, приложение на переднем плане.

### 5.4 Что делает ядро со встряхиванием

Игнорирует, если: настройка выключена, сервер без `feedback`, человек не вошёл или не одобрен (тогда ничего не
спрашивает), уже открыт S46/S46b, идёт тур, онбординг, запись голоса или открыта клавиатура (тряска в транспорте при
наборе), и в течение 10 с после прошлого вопроса. Иначе: снимок (§4), лёгкая вибрация `app.haptic light`, вопрос S46b.

## 6. Уведомление в Telegram

- `rpc.TelegramHooks` получает метод `NotifyAdminsFeedback(ctx, FeedbackNotice) error`; реализует `bot.AppHooks`
  (только отправка, кнопки обрабатывает процесс бота). Hooks нет (нет токена) или нет админов — ничего, строка `info`
  в журнал. Вызывается в фоне после коммита, с таймаутом 20 с; ошибка — `warn` в журнал, отзыв от этого не страдает.
- Текст (HTML, всё человеческое экранировано), на языке уведомлений админам (как `NotifyAdminsNewAccount`):

  ```
  Ошибка · №123 · Саша (@sasha, id 412…)        // Идея / Другое; встряхиванием — «· встряхнул»
  iOS 27.2 · iPhone17,1 · 1.0.0 (42) · /today

  <текст, ≤ 700 знаков, дальше «…»>

  Целиком и журнал — в приложении: Настройки → Админ → Отзывы
  ```

- Со снимком — `SendPhoto` (снимок как есть, подпись ≤ 1024 знаков), без — `SendHTML`. Кнопки
  `👀 Видел` / `✅ Готово` (`fb:seen:<id>`, `fb:done:<id>`): процесс бота проверяет, что нажал админ, ставит статус
  (`Store.SetFeedbackStatus`) и правит клавиатуру на «Видел — Саша» / «Готово — Саша».
- Не больше 20 уведомлений в час на сервер: сверх — одно «Ещё 7 отзывов за час — в приложении» в конце часа.
- Копия в Telegram (текст, имя, снимок) остаётся в чатах админов: удаление аккаунта и чистка по сроку её не трогают
  (`deleteMessage` бота работает только 48 часов). Политика конфиденциальности говорит это прямо, когда уведомления
  включены (`httpsite.Config.FeedbackTelegram`: токен бота и `TELEGRAM_ADMIN_USERS`).
- Снимки чужих отзывов, открытые админом в S47/S47b, — файлы `feedback-admin/<id>-<edge>-…` на его телефоне на одну
  сессию: новое имя на каждую загрузку (кэш картинок по пути не покажет снимок другого сервера), удаляются при каждом
  старте приложения и выходе (`wipe_user_data`). Строки S47 берут миниатюру 256, S47b — 1280.

## 7. Экраны админа

### 7.1 Вход

S32 «Админ: люди и объявления» (только `is_admin`) остаётся; на S35 под карточкой системы — строка `message-circle`
«Отзывы» / «3 новых · последний сегодня, 14:05» с бейджем `new_count` → S47. Бейдж строки S32 = ждущие доступа +
новые отзывы. На сервере без `feedback` строки нет.

### 7.2 S47 и S47b

Описаны в DESIGN.md (§9 ниже повторяет). Открытие S47b ставит `SEEN`, если был `NEW` (через очередь записей, без
ожидания). «Готово» / «Снова новый» — `SetFeedbackStatus`. Скопировать диагностику — `app.share_text` с её текстом.

### 7.3 Ответ человеку — не в v1

Тривиально не получается: у отзыва нет обратного канала в приложении (нужен экран «Мои сообщения» и выдача ответов
человеку). Админ отвечает сам: в S47b есть «Написать в Telegram» (`https://t.me/<username>`, если у автора есть
Telegram-ник) — это ссылка, не функция сервера. Поле ответа добавится отдельным ADR, если бета покажет, что нужно.

## 8. Тур (S48)

### 8.1 Когда

- `Settings.tour_seen: u32` (на устройстве, `hz-core::storage`, общий для приложения: выход не стирает — тур не про
  данные человека). `TOUR_VERSION = 1` в `hz-core`.
- Показывается, когда `tour_seen < TOUR_VERSION`, человек одобрен, онбординг не идёт (`onboarding.active = false`) и
  маршрутный страж привёл бы на «Сегодня»: сразу после последнего шага онбординга (`flow::advance` → `None`) и при
  первом холодном старте после обновления у тех, кто онбординг уже прошёл. Сначала тур, потом «Сегодня» под ним.
- «Пропустить», «Готово» и системное «Назад» на первой карточке — `tour_seen = TOUR_VERSION`. Закрытие приложения на
  середине — тур покажется снова при следующем старте (он короткий).
- Настройки → «Показать тур снова» открывает S48 с первой карточки, `tour_seen` не трогает.

### 8.2 Карточки (ru / en)

Заголовок — `H1`, текст — `BODY`, ≤ 3 строк на 320 pt при обычном размере текста.

| # | Картинка (векторы, §8.3) | ru | en |
|---|---|---|---|
| 1 | плёнка из трёх фото → карточка черновика «Нашлось» с галочкой | **Фото находятся сами** · Снимай еду как обычно — я сам найду снимки в галерее, соберу их в приём и положу черновик во «Нашлось». Тебе — только подтвердить. | **Photos find themselves** · Shoot your food as usual — I'll find the photos in your library, group them into a meal and put a draft in «Found». You just confirm it. |
| 1′ | (галерея не просматривается: автоимпорт выключен или нет доступа к фото; сборка для Play — без последней фразы) та же картинка | **Сфотографируй — и готово** · Нажми «+» и сфотографируй еду или выбери снимки из галереи — соберу приём и положу черновик во «Нашлось». Чтобы я находил их сам, включи в Настройках «Искать еду в галерее». | **Take a photo, that's it** · Tap «+» and take a photo or pick some from your gallery — I'll make a meal of them and put a draft in «Found». To have me find them myself, turn on «Find food in the gallery» in Settings. |
| 2 | черновик с тремя кнопками поправок и строкой ввода с микрофоном | **Поправить — одним касанием** · Под черновиком — кнопки вроде «Половина» или «Без соуса». Не то — скажи словами или голосом, а любую цифру поправь руками. | **Fix it in one tap** · Under a draft there are buttons like «Half» or «No sauce». Not quite right? Say it in words or by voice, or change any number by hand. |
| 3 | карточка воды с кнопками «+250» и зелёной бутылкой «750» | **Вода и свои ёмкости** · Жми +250 или +500. Сфотографируй свою бутылку один раз — она станет кнопкой, а на фото я её узнаю сам. | **Water and your own bottles** · Tap +250 or +500. Take one photo of your bottle — it becomes a button, and I'll recognise it in photos too. |
| 3′ | (сервер без `water_containers`) карточка воды с «+250 / +330 / +500» | **Вода — в одно касание** · Жми +250 или +500 на «Сегодня» или в «+». Вода из чая и супа посчитается сама. | **Water in one tap** · Tap +250 or +500 on «Today» or under «+». Water from tea and soup is counted by itself. |
| 4 | тарелка дня и три строки ленты, над ними дата со стрелкой | **День и история** · На «Сегодня» — весь день по порядку: еда, вода, движение. Нажми на дату — откроется история и любой прошлый день. | **Your day and its history** · «Today» shows the whole day in order: food, water, movement. Tap the date to open the history and any past day. |
| 5 | телефон с дугами встряхивания и листом «Сообщить о проблеме» | **Что-то не так — встряхни** · Встряхни телефон или открой Настройки → «Сообщить о проблеме». Приложу снимок экрана и сведения о приложении — всё покажу до отправки. | **Something wrong? Shake it** · Shake your phone or open Settings → «Report a problem». I'll attach a screenshot and app details — and show you all of it before sending. |
| 5′ | (без встряхивания: нет датчика или выключено) тот же лист без дуг | **Что-то не так — напиши** · Настройки → «Сообщить о проблеме»: приложу снимок экрана и сведения о приложении — всё покажу до отправки. | **Something wrong? Tell us** · Settings → «Report a problem»: I'll attach a screenshot and app details — and show you all of it before sending. |
| 5″ | (сервер без `feedback`) конверт | **Что-то не так — напиши** · Контакт поддержки — в Настройках, внизу. Пара слов и снимок экрана помогут быстрее всего. | **Something wrong? Tell us** · The support contact is at the bottom of Settings. A few words and a screenshot help most. |

Кнопки: Tertiary «Пропустить» / "Skip" в верхнем правом углу (нет на последней), точки-шаги (§9 онбординга, `kit.rs`),
Primary L «Дальше» / "Next", на последней «Понятно, к дневнику» / "Got it, to my diary". Свайп влево/вправо листает;
VoiceOver/TalkBack — каждая карточка один элемент «Карточка 2 из 5. Поправить — одним касанием. …», кнопки отдельно.

### 8.3 Картинки и раскладка

- Картинка — `hz-ui::screens::tour::art`, собрана из настоящих компонентов в масштабе 0,8 на макетных данных (`mock`):
  черновик §9.12, тарелка §9.14, кнопки воды §9.17, плюс простые контуры (телефон, дуги, конверт, плёнка) путями gpui
  или SVG в `assets/art/tour-*.svg` (по одному на карточку, два цвета: `ink` линия + `accent`/`water` пятно, светлый и
  тёмный варианты как `login-*.svg`). Без фото и растров, без эмодзи.
- 320–430 pt по ширине: картинка — блок высотой `min(42 % высоты, 300)` по центру, текст под ней, кнопки на
  нижней полосе. На 320 × 568 (iPhone SE 1) и тексте 1,3+ картинка уменьшается до 160 и текст прокручивается, кнопки
  остаются видны. Уменьшение движения — карточки сменяются без сдвига (opacity 120 мс).
- Галерея `hz-desktop`: S48a…S48e (ru и en, светлая и тёмная) на 320 и 430.

## 9. Экраны в DESIGN.md (добавляются в том же изменении, что и приложение)

Раскладка S46–S48 после «Эмали» — в DESIGN.md §10 (отправка в шапке листа, вложения плашками, новые картинки тура);
правила, состояния и тексты — здесь.

### S46 · Сообщить о проблеме — лист (из S32 и после S46b)

Заголовок `H2` «Сообщить о проблеме» / "Report a problem" + закрыть. Сегменты «Ошибка · Идея · Другое» (по умолчанию
«Ошибка»). Поле (§9.8) 4–8 строк, фокус сразу, плейсхолдер «Что случилось? Что ты делал перед этим?» / "What happened?
What were you doing before?", счётчик с 3500 знаков. Блок «Снимок экрана»: превью 96 pt по высоте (пропорции экрана,
радиус 12, 1 px `line`) + `CAPTION` `ink3` «На снимке может быть твой дневник — его увидит только администратор» и
44-кнопка `x` «Убрать снимок» (вернуть — нельзя, лист говорит «Снимок убран»); снимка нет — блока нет. Блок
«Что ещё приложу»: строка-переключатель «Сведения о приложении» (по умолчанию вкл.) с шевроном «Показать» → под ним
моноширинный (Rubik, `CAPTION`) список полей §3.1 и строк журнала ровно как уйдёт, свёрнут по умолчанию. Primary L
«Отправить» (выкл., пока текст пуст) → `SubmitFeedback` через очередь: лист закрывается сразу, тост «Спасибо!
Отправил — №123» / "Thanks! Sent — #123"; без связи «Отправлю, как появится связь» / "I'll send it when you're back
online". Ошибка лимита — баннер `Attention` с текстом сервера. Тексты черновика не теряются при закрытии жестом
(спрашивает «Не отправлять?»). Галерея: S46 (со снимком), S46b, S46c (сведения раскрыты), S46d (без снимка, en).

### S46b · Встряхнул? — карточка-диалог (§9.10)

`message-circle` 28 `accent_ink`; `H3` «Сообщить о проблеме?» / "Report a problem?"; `CAPTION` «Сделал снимок
экрана — приложу его, если захочешь.»; Primary M «Сообщить» (→ S46 с этим снимком), Tertiary «Отмена»,
текст-кнопка `ink3` «Не спрашивать при встряхивании» (→ настройка выкл., тост «Выключил. Включить — в Настройках»).

### S47 · Админ: отзывы — `/admin/feedback` (только `is_admin`, сервер с `feedback`)

Top bar «‹ Люди» · «Отзывы»; сегменты «Новые · Все · Готово» (`statuses` = `[NEW]` / `[]` / `[DONE]`; «Новые» с
бейджем). Строки (мин. 64): слева иконка вида (`triangle-alert` `bad_ink` ошибка, `sparkles` `accent_ink` идея,
`message-circle` `ink2` другое), `BODY_M` имя автора, `CAPTION` `ink3` «№123 · сегодня, 14:05 · iOS 1.0 (42)», две
строки текста `BODY` (`line_clamp(2)`), справа миниатюра снимка 44 (если есть) и точка `accent` у новых. Тап → S47b.
Внизу страницы — «Ещё» (`next_before_id`). Пусто: пустое состояние «Пока тихо / Новых сообщений нет». Галерея: S47,
S47c (пусто).

### S47b · Отзыв — `/admin/feedback/:id`

Top bar «‹ Отзывы» · «№123»; карточка автора (аватар, имя, «@sasha · id 412 · из Telegram и приложения»); тег вида и
статуса; текст целиком (`BODY`, выделяемый); снимок (ширина колонки, радиус 12, тап — просмотр во весь экран как фото
приёма, `GetFeedbackScreenshot(max_edge 1280)`); группа «Сведения» — пары ключ/значение §3.1, затем журнал моноширинным
`CAPTION`, ошибки `bad_ink`, кнопка `share-2` «Скопировать сведения»; нижняя полоса: Primary M `check` «Готово» (или
Secondary «Снова новый» у готового), Tertiary «Написать в Telegram» (только с ником). Галерея: S47b.

### S48 · Тур — `/tour` (поверх всего, без tab bar)

§8: пять карточек, фон `bg` со скатертью логина на 6 % (как S01), картинка, заголовок, текст, точки, кнопки. Галерея:
S48a–S48e, S48a′ (`S48i`: галерея не просматривается — фото через «+», в сборке не для Play ещё и указатель на
Настройки), S48c′ (вода без ёмкостей), S48e′/S48e″.

### S32 · Настройки — изменения

Новая группа `SECTION` «помощь» / "help" перед группой выхода: `message-circle` «Сообщить о проблеме» / "Report a
problem" (→ снимок предыдущего экрана → S46; сервер без `feedback` или аккаунт не одобрен → `app.open_url` контакта
`contact` (mailto: для e-mail) или `support_url`; нет обоих — строки нет); переключатель «Встряхнуть, чтобы сообщить» /
"Shake to report" с подписью «открою «Сообщить о проблеме»» (iOS: «… если включено «Встряхивание для отмены»»;
скрыт без датчика и на сервере без `feedback`); `sparkles` «Показать тур снова» / "Show the tour again" (→ S48).
`Settings.shake_to_report: bool` (по умолчанию `true`, общий для приложения).

## 10. Совместимость

| Кто с кем | Что происходит |
|---|---|
| Новое приложение, старый сервер | `feedback = false` (поля нет): «Сообщить о проблеме» открывает контакт поддержки, встряхивание не слушается (`app.shake enabled: false`), строки «Отзывы» нет, тур — карточка 5″. Вызванный всё же `SubmitFeedback` отвечает `UNIMPLEMENTED` — приложение ведёт себя так же и снимает отзыв из очереди, предложив контакт (текст сохраняется в буфер обмена) |
| Старое приложение, новый сервер | Ничего не меняется; `ListFeedback` и прочие не зовутся. Отзывы приходят только от новых приложений |
| Новое приложение, старая нативная сторона (сборка без новых op) | `app.shake` → `not_found`: встряхивания нет (переключатель скрыт); `app.screenshot` → `not_found`: только снимок gpui |
| Сервер без бота / без `TELEGRAM_ADMIN_USERS` | Telegram-уведомлений нет (ADR-0002), отзывы видны в S47; нет ни одного админа — отзывы копятся, `GetSystemStatus` не меняется, оператор видит их в базе |

## 11. Изменения proto (сделаны в этом изменении; Go сгенерирован `make proto`, Rust собирает при сборке)

`feedback.proto` (новый файл, импортирует `account.proto` ради `Platform`):

```proto
service FeedbackService { rpc SubmitFeedback(SubmitFeedbackRequest) returns (SubmitFeedbackResponse); }
enum FeedbackKind { UNSPECIFIED = 0; BUG = 1; IDEA = 2; OTHER = 3; }          // FEEDBACK_KIND_*
enum FeedbackSource { UNSPECIFIED = 0; SETTINGS = 1; SHAKE = 2; }             // FEEDBACK_SOURCE_*
enum FeedbackStatus { UNSPECIFIED = 0; NEW = 1; SEEN = 2; DONE = 3; }          // FEEDBACK_STATUS_*
message FeedbackLogLine { Timestamp at = 1; string level = 2; string target = 3; string message = 4; }
message FeedbackDiagnostics { string app_version = 1; string build = 2; Platform platform = 3; string os_version = 4;
  string device_model = 5; string flavor = 6; string locale = 7; string device_locale = 8; string timezone = 9;
  string server_url = 10; int64 user_id = 11; int32 api_revision = 12; string screen = 13; bool online = 14;
  int32 queued_writes = 15; int32 queued_uploads = 16; Timestamp last_sync_at = 17; repeated FeedbackLogLine log = 18;
  int32 log_dropped = 19; }
message SubmitFeedbackRequest { string client_feedback_id = 1; FeedbackKind kind = 2; string text = 3;
  FeedbackDiagnostics diagnostics = 4; bytes screenshot = 5; string screenshot_mime = 6; FeedbackSource source = 7;
  Timestamp created_at = 8; }
message SubmitFeedbackResponse { int64 feedback_id = 1; bool duplicate = 2; }
message FeedbackReport { int64 id = 1; Timestamp received_at = 2; Timestamp created_at = 3; int64 user_id = 4;
  string display_name = 5; string username = 6; FeedbackKind kind = 7; FeedbackSource source = 8; string text = 9;
  FeedbackDiagnostics diagnostics = 10; bool has_screenshot = 11; int32 screenshot_width = 12;
  int32 screenshot_height = 13; FeedbackStatus status = 14; Timestamp status_at = 15; int64 status_by_user_id = 16; }
message ListFeedbackRequest { repeated FeedbackStatus statuses = 1; int32 limit = 2; int64 before_id = 3; }
message ListFeedbackResponse { repeated FeedbackReport reports = 1; int32 new_count = 2; int64 next_before_id = 3; }
message SetFeedbackStatusRequest { int64 feedback_id = 1; FeedbackStatus status = 2; }
message SetFeedbackStatusResponse { FeedbackReport report = 1; int32 new_count = 2; }
message GetFeedbackScreenshotRequest { int64 feedback_id = 1; int32 max_edge = 2; }
message GetFeedbackScreenshotResponse { bytes data = 1; string mime = 2; int32 width = 3; int32 height = 4; }
```

`admin.proto` (импортирует `feedback.proto`), `AdminService`:
`rpc ListFeedback(ListFeedbackRequest) returns (ListFeedbackResponse);`
`rpc SetFeedbackStatus(SetFeedbackStatusRequest) returns (SetFeedbackStatusResponse);`
`rpc GetFeedbackScreenshot(GetFeedbackScreenshotRequest) returns (GetFeedbackScreenshotResponse);`

`account.proto`: `GetServerInfoResponse` + `bool feedback = 15;`.

Сервер пока отвечает на всё новое `UNIMPLEMENTED` (встроенные `Unimplemented*Server`) и `feedback = false`.

## 12. Разделение работы

1. **Сервер:** схема §1.1, `postgres/feedback.go` (вставка с лимитом и идемпотентностью, список, статус, удаление,
   слияние, чистка по сроку), `internal/feedback` (проверки, `scrub` + золотые примеры, общие с Rust), `rpc/feedback.go`
   и три RPC админа, `bigRequests`, `feedback = true` + `apiRevision = 4`, абзац `/privacy`. Тесты: правила, вычистка,
   `make test-db` (лимит, повтор, удаление аккаунта вместе со снимком, слияние).
2. **Бот:** `AppHooks.NotifyAdminsFeedback` (текст §6, фото с подписью, лимит в час), колбэки `fb:seen:`/`fb:done:` в
   процессе бота. Тест текста (экранирование, обрезка, ru/en).
3. **Ядро (`hz-core`):** `diag` (кольцо, файл, `scrub`, сборка `FeedbackDiagnostics`), отзыв в очереди записей
   (файл снимка в кэше), `ServerInfo.feedback`, `Settings.shake_to_report` и `tour_seen`, `TOUR_VERSION`, события
   `shake`, op `app.shake`/`app.screenshot` в `NativePlatform` + фейки.
4. **Интерфейс (`hz-ui`):** S46, S46b, S47, S47b, S48 (+ `art`), изменения S32 и S35, снимок через `offscreen`,
   маршруты, строки ru/en (`t!`/`tf!`), галерея, DESIGN.md (§2 навигация, §6 иконки, §10 экраны).
5. **Натив:** iOS `HZWindow` + `app.shake`/`app.screenshot` (`AppOps.swift`), Android акселерометр в `MainActivity` +
   те же op (`AppBridge.kt`), BRIDGE.md.
6. **Проверка:** встряхивание на живых телефонах (ложные срабатывания в кармане и в транспорте — пауза и вопрос S46b
   их гасят), снимок gpui на iPhone и Pixel (сравнить с системным), отзыв без сети → после сети.

## Открытые вопросы

- Ответ админа человеку (`reply` в отзыве + «Мои сообщения» в настройках) — отдельно, если понадобится (§7.3).
- Нужна ли кнопка «Сообщить» прямо в баннерах ошибок (`Error` §9.19) с текстом ошибки в диагностике? Удобно, но
  сначала посмотрим, что приходит из настроек и встряхивания; `FeedbackSource` тогда получит значение `ERROR`.
- Ждущие доступа тоже могли бы писать (F3 сейчас не пускает). Если в бете окажется, что люди застревают на S02 без
  контакта, — открыть `SubmitFeedback` для `PENDING` с лимитом 2 в сутки и без снимка.
