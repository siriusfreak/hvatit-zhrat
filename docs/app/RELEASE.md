# Выпуск «Хватит жрать» в App Store и Google Play

Цель: когда ключи появятся, релиз — это «положить ключи в менеджер секретов, скопировать в секреты GitHub,
нажать Run workflow». Всё, что можно было подготовить без аккаунтов Apple и Google, уже в репозитории; ниже — что
создать, куда положить и как выпускать. Документ годится и для официальной сборки, и для
[своего форка](../selfhost.md#11-свой-форк-приложения): bundle id `ru.siriusfrk.hvatit` и адреса
`https://<сервер>/…` ниже замените своими. Сервер, на котором открывается приложение из магазина, задаёт при
сборке переменная `HZ_SERVER` (§ 2 и § 6): без неё релизные скрипты не собирают.

## 0. Что уже готово

| Что | Где | Когда работает |
|---|---|---|
| CI бэкенда: gofmt, `go mod tidy -diff`, `go vet`, `go test -race` на Postgres 16; `buf lint`, `buf format`, `buf breaking` к базовой ветке, `gen/` совпадает с `buf generate` | `.github/workflows/backend.yml` | push в `master` и PR, если менялись Go, proto или что-то в `internal/` и `cmd/` (шаблоны страниц, промпт, шрифты, testdata) |
| CI приложения: `cargo fmt`, clippy и тесты `hz-core`; Android: библиотека Rust (cargo-ndk), debug-APK обоих flavor'ов, unit-тесты Kotlin, проверка страниц 16 КБ; APK в артефактах (3 дня) — только у запуска вручную | `.github/workflows/app.yml` | push в `master` и PR, если менялись `app/` или `proto/`; вручную — с APK |
| iOS: сборка для симулятора (без сертификата), артефакт на 3 дня | `.github/workflows/ios.yml` | вручную и на тегах `v*` — macOS-минуты дорогие |
| Подписанный AAB → Google Play (internal, closed, production) | `.github/workflows/release-android.yml`, `app/mobile/release-android.sh` | вручную, нужны ключи Android |
| Архив, подпись, загрузка в TestFlight | `.github/workflows/release-ios.yml`, `app/mobile/release-ios.sh` | вручную, нужны ключи Apple |
| Проверка длины текстов магазинов | `.github/workflows/store.yml`, `docs/app/store/check.py` | при правке `docs/app/store/` |
| Обновления зависимостей (Go, Cargo, Gradle, Actions) | `.github/dependabot.yml` | раз в неделю |
| Тексты магазинов, ответы о данных, заметки для проверки, план скриншотов (сама политика — страница сервера, § 3.6) | [`docs/app/store/`](store/README.md) | — |

Ветка по умолчанию на GitHub — `master`. Ветка `app` проверяется, как только открыт PR `app → master`.
Все действия в workflow закреплены по коммиту (с версией в комментарии), права — только `contents: read`.
Без секретов release-workflow завершаются зелёными с уведомлением «skipped» и ничего не собирают, а для
iOS даже не запускают macOS-машину.

## 1. Версии и номера сборок

- **Версия** (`X.Y.Z`) одна на обе платформы: `[workspace.package] version` в `app/Cargo.toml`. Скрипты
  передают её в `MARKETING_VERSION` (CFBundleShortVersionString) и в `-Phz.versionName`. Сейчас там
  `0.1.0`; для первого релиза в магазинах разумно поднять до `1.0.0`. После правки версии обязательно
  обновить `app/Cargo.lock` (`cargo update --workspace` в `app/`) и закоммитить оба файла: CI собирает с
  `--locked`.
- **Номер сборки** = номер запуска release-workflow (`github.run_number`) + репозиторная переменная
  `HZ_BUILD_OFFSET` (по умолчанию 0) → `CURRENT_PROJECT_VERSION` (CFBundleVersion) и `-Phz.versionCode`.
  У iOS и Android счётчики свои. Номер должен расти: App Store не принимает повтор в пределах версии,
  Google Play — повтор вообще.
- **«Re-run» запуска** сохраняет его номер: если первая попытка уже загрузила сборку, запускайте workflow
  заново кнопкой Run workflow, а не Re-run.
- **Локальная сборка** требует `HZ_BUILD_NUMBER` явно — больше последнего загруженного. После неё поднимите
  смещение, чтобы CI продолжил выше: `gh variable set HZ_BUILD_OFFSET --body 100 -R <владелец>/<репозиторий>`.
- **Тег** `vX.Y.Z` на коммите релиза запускает сборку для симулятора; release-workflow, запущенные с тега,
  проверяют, что тег совпадает с версией в `app/Cargo.toml`.

## 2. Ключи и секреты GitHub

Ключи живут в вашем менеджере секретов (1Password, Bitwarden, pass, KeePassXC…), а release-workflow читают их копии
из секретов GitHub. Что хранить:

| Ключ | Поля | Что это |
|---|---|---|
| ключ App Store Connect API | Team ID, Key ID, Issuer ID (текст), файл `AuthKey_<KEYID>.p8` и он же в base64, по желанию числовой Apple ID приложения | подпись и загрузка в TestFlight (§ 3.2) |
| ключ загрузки Google Play | хранилище PKCS12 (файл и base64), его пароль (он же пароль ключа), alias `upload`, сертификат `upload_certificate.pem` и его SHA-256 | подпись AAB (§ 4.2) |
| сервисный аккаунт Play | JSON (одной строкой), e-mail аккаунта | загрузка в Google Play (§ 4.4) |
| демо-аккаунт для проверяющих | вход (приглашение или учётная запись сервиса входа) | App Review и Google Play (§ 3.8) |
| по желанию: Apple Distribution | `.p12` в base64, его пароль, профиль в base64 | только ручная подпись iOS (§ 3.3) |

| Секрет GitHub (Settings → Secrets and variables → Actions) | Что в нём | Нужен |
|---|---|---|
| `APPLE_TEAM_ID` | Team ID | release-ios |
| `ASC_KEY_ID` | Key ID ключа App Store Connect | release-ios |
| `ASC_ISSUER_ID` | Issuer ID | release-ios |
| `ASC_KEY_P8_BASE64` | `AuthKey_<KEYID>.p8` в base64 | release-ios |
| `IOS_DIST_P12_BASE64`, `IOS_DIST_P12_PASSWORD`, `IOS_APPSTORE_PROFILE_BASE64` | сертификат, пароль и профиль Apple Distribution | только ручная подпись |
| `HZ_UPLOAD_KEYSTORE_BASE64` | хранилище ключа загрузки в base64 | release-android |
| `HZ_UPLOAD_KEYSTORE_PASSWORD` | его пароль | release-android |
| `HZ_UPLOAD_KEY_ALIAS` | alias ключа | по желанию (по умолчанию `upload`) |
| `HZ_UPLOAD_KEY_PASSWORD` | — | только если пароль ключа отличается (у PKCS12 — никогда) |
| `HZ_PLAY_SERVICE_ACCOUNT_JSON` | JSON сервисного аккаунта | загрузка в Google Play |

Переменные (не секреты): `HZ_SERVER` (сервер, на котором открывается приложение, `https://<сервер>`;
обязательна: без неё release-workflow падают в preflight, ничего не собрав), `HZ_ALLOW_NO_SERVER` (`1` —
сборка без своего сервера, которая начинает с его выбора; тогда `HZ_SERVER` не нужна), `HZ_BUILD_OFFSET`
(смещение номеров сборок), `HZ_PLAY_CLOSED_TRACK` (имя трека закрытого тестирования, по умолчанию `alpha`).
`HZ_SERVER` выбирают раз и навсегда: id записей Здоровья и Health Connect у сервера сборки — без адреса
сервера, у других серверов — с ним (`app/crates/hz-core/src/health.rs`), так что сборка с другим `HZ_SERVER` у
тех, кто уже синхронизировал дневник, запишет его в Здоровье второй раз. `app.yml` и `ios.yml` тоже берут
`HZ_SERVER` для отладочных сборок, если она задана.

Копирование — каналом из менеджера секретов в `gh secret set`, чтобы значения не попадали ни в историю оболочки,
ни в аргументы команд:

```sh
R=<владелец>/<репозиторий>
<команда, печатающая Team ID> | gh secret set APPLE_TEAM_ID -R "$R"
base64 < AuthKey_XXXXXXXXXX.p8 | tr -d '\n' | gh secret set ASC_KEY_P8_BASE64 -R "$R"
gh secret list -R "$R"
```

Ротация: новое значение в менеджере секретов → та же строка.

Окружения GitHub (Settings → Environments) в приватном репозитории: на Free их нет вовсе; на Pro и Team есть
секреты окружения и правило «Deployment branches and tags» (например, только `master` и теги `v*`), но **нет**
обязательного подтверждения (required reviewers) и таймера ожидания — для приватных репозиториев они только в
GitHub Enterprise. Значит, окружение `release` (секреты релиза в нём и `environment: release` в job'ах `build`
и `archive`) на Pro закроет секреты от запусков с других веток, но не потребует ничьего «да»: релиз
по-прежнему запускает любой, у кого есть право записи в репозиторий.

## 3. Apple

### 3.1 Что создать

1. **Apple Developer Program** (платный, 99 USD в год): developer.apple.com/programs → Enroll, Apple Account с
   двухфакторной защитой. Частное лицо — продавцом в App Store будет ваше имя; организация — нужен D-U-N-S.
   Бесплатный аккаунт не умеет ни раздавать приложение, ни push.
2. **Team ID**: developer.apple.com/account → Membership details (10 символов) → в менеджер секретов, к ключу App
   Store Connect. Он же нужен бэкенду (`APPLE_TEAM_ID` для `/.well-known/apple-app-site-association`)
   и для разработки на своём iPhone (`DEVELOPMENT_TEAM=… app/mobile/build-ios.sh device`).
3. **Bundle ID**: Certificates, Identifiers & Profiles → Identifiers → «+» → App IDs → App → Explicit
   `ru.siriusfrk.hvatit`, описание «Hvatit». Capabilities: **HealthKit** (с фоновой доставкой: она уже в
   `app/mobile/ios/Hvatit.entitlements`, `com.apple.developer.healthkit.background-delivery`). Позже —
   Push Notifications, Associated Domains, Sign in with Apple (если решите, § 3.8). При автоматической подписи
   Xcode сам дополнит App ID и профили по entitlements (`-allowProvisioningUpdates`); App ID лучше всё же
   создать руками — так видно, что включено.
4. **Устройство**: Devices → «+» — свой iPhone (UDID: Finder → iPhone → щёлкнуть по строке под именем).
   Архив подписывается профилем разработки, а его нельзя создать для команды без единого устройства.
5. **Запись приложения в App Store Connect**: appstoreconnect.apple.com → Apps → «+» → New App: iOS, имя
   «Хватит жрать» (имена уникальны во всём магазине), основной язык — русский, Bundle ID
   `ru.siriusfrk.hvatit`, SKU `hvatit-zhrat`, полный доступ. Числовой Apple ID приложения (App Information →
   Apple ID) — туда же, к ключу (нужен только для ручных вызовов API).
6. **App Information**: категория «Здоровье и фитнес», вторая — «Еда и напитки»; политика
   `https://<сервер>/privacy` (что на ней должно быть — § 3.6); поддержка
   `https://<сервер>/support`; возрастной рейтинг —
   анкета (насилия и прочего нет; ожидаемо 4+ или 9+); цена — бесплатно; страны — см. § 3.7 о Франции; для
   России учтите 152-ФЗ: персональные данные её граждан хранят в России, а сервер может стоять в другой стране.
7. **Статус трейдера в ЕС (DSA)**: App Store Connect → Business / App Information → «Digital Services Act»:
   без ответа приложение не показывается в странах ЕС. Некоммерческое бесплатное приложение частного лица —
   обычно «не трейдер»; трейдер обязан опубликовать адрес, телефон и e-mail.
8. Позже, для серверных push: **ключ APNs** (Certificates, Identifiers & Profiles → Keys → «+» → Apple Push
   Notifications service) → в менеджер секретов (Key ID, Team ID, файл `.p8`): это секрет сервера, не CI.

### 3.2 Ключ App Store Connect API (для подписи и загрузки)

App Store Connect → Users and Access → Integrations → App Store Connect API → **Team Keys**. В первый раз
владелец аккаунта (Account Holder) нажимает Request Access и принимает условия. Затем Generate API Key: имя
`hvatit-ci`, роль **Admin** — только Admin может пользоваться облачными сертификатами распространения
(cloud-managed distribution certificate), с ролью App Manager автоматическая подпись на CI падает. Скачать
`AuthKey_<KEYID>.p8` (Apple отдаёт его один раз), записать Key ID и Issuer ID (UUID над списком ключей).

Сохраните в менеджере секретов Team ID, Key ID, Issuer ID и сам файл, а для CI — его base64
(`base64 < AuthKey_XXXXXXXXXX.p8 | tr -d '\n'`), и удалите локальную копию.

На каждом запуске на чистой машине Xcode создаёт себе сертификат Apple Development для архива: старые иногда
стоит удалять в Certificates (или перейти на ручную подпись).

### 3.3 Ручная подпись (если автоматическая не подходит)

Нужны сертификат **Apple Distribution** и профиль **App Store** для `ru.siriusfrk.hvatit`:
Xcode → Settings → Accounts → Manage Certificates → «+» → Apple Distribution → правой кнопкой → Export
(`.p12` с паролем); Profiles → «+» → App Store Connect → App ID → этот сертификат → имя «Hvatit App Store»
→ скачать. В менеджер секретов — `.p12` в base64, его пароль и профиль в base64; в GitHub —
`IOS_DIST_P12_BASE64`, `IOS_DIST_P12_PASSWORD`, `IOS_APPSTORE_PROFILE_BASE64`; запуск release-ios с
`signing = manual`. Ключ App Store Connect всё равно нужен — для загрузки (роль App Manager достаточна).
Профиль живёт год, сертификат — год; при включении новой способности (push) профиль пересоздают.

### 3.4 Выпуск в TestFlight

1. GitHub → Actions → **release-ios** → Run workflow (ветка `master` или тег), `upload = xcode`.
2. Через 10–30 минут сборка появляется в App Store Connect → TestFlight (письмо «has completed processing»).
   Если пришло письмо ITMS-… — исправить и выпустить следующую сборку.
3. **Внутреннее тестирование**: до 100 человек с доступом к App Store Connect (Users and Access), сборки
   доступны сразу. Галочка `internal_only` делает сборку только внутренней.
4. **Внешнее тестирование**: группа (например, «Семья») → тестировщики по e-mail или публичная ссылка, до
   10 000 человек. Первая сборка каждой версии проходит Beta App Review (обычно меньше суток): заполнить Test
   Information — описание, e-mail для отзывов, данные демо-аккаунта ([store/review-notes.md](store/review-notes.md)).
   Сборка в TestFlight живёт 90 дней.
5. Проверка с телефона: TestFlight → установить → войти → согласие на ИИ → фото → черновик → «Подтвердить»;
   Apple Health; уведомления; удаление аккаунта.

### 3.5 Публикация в App Store

App Store Connect → приложение → версия `X.Y.Z` (номер — из `app/Cargo.toml`):
- тексты из [store/listing-ru.md](store/listing-ru.md) и [store/listing-en.md](store/listing-en.md),
  скриншоты по [store/screenshots.md](store/screenshots.md) (по текущей справке обязателен iPhone «Dynamic Island,
  средний экран» 1206 × 2622; приложение заявлено и для iPad — `TARGETED_DEVICE_FAMILY "1,2"`, значит нужны и
  скриншоты iPad 13″, либо оставить только iPhone, см. вопросы);
- «Конфиденциальность приложения» — по [store/app-privacy.md](store/app-privacy.md);
- «Информация для проверки» — по [store/review-notes.md](store/review-notes.md), с демо-аккаунтом и образцами фото;
- выбрать сборку → Submit for Review → выпуск вручную или сразу после одобрения.

### 3.6 Конфиденциальность: политика, App Privacy и манифест

**Политика одна — страница сервера.** `https://<сервер>/privacy` отдаёт `foodbot api` из
`internal/httpsite/templates/privacy.tmpl`, там же `/support` и `/delete-account` (`support.tmpl`,
`delete.tmpl`). Эту ссылку получают App Store Connect, Play Console и экран согласия в приложении; копии текста
в `docs/` нет, чтобы не было двух политик. Правка политики — это правка шаблона (его проверяет
`internal/httpsite/site_test.go`), новая дата `policyUpdated` в `internal/httpsite/site.go`, новый образ и
выкладка `foodbot api`. Кто оператор, контакт, страна, сроки хранения — настройки сервера (`SITE_OPERATOR_NAME`,
`SUPPORT_CONTACT`, `DATA_LOCATION`, `LOG_RETENTION`, `BACKUP_RETENTION`, [docs/selfhost.md](../selfhost.md),
раздел 10); пока они пусты, на страницах стоят заглушки.

Перед отправкой в магазины страница должна говорить то же, что ответы о данных
([store/app-privacy.md](store/app-privacy.md), [store/data-safety.md](store/data-safety.md)) и код:

1. **Удаление** — тем же путём, что в приложении (DESIGN.md S32, S34): «Настройки» (аватар на экране
   «Сегодня») → «Удалить аккаунт и данные». Без приложения — запрос по e-mail, описанный на `/delete-account`,
   срок — 30 дней. И исключение: у аккаунта, которому администратор закрыл доступ, после удаления остаётся
   только отметка о блокировке — идентификатор входа без имени, e-mail и дневника
   (`DeleteAccountData` в `internal/store/postgres/accounts.go`), иначе удаление снимало бы блокировку.
2. **Telegram-бот** работает на старом коде, экрана согласия у него нет (ADR A18): всё, что ему присылают,
   уходит в Anthropic. Политика должна сказать это прямо и назвать основание, а не обещать согласие и там
   (отдельного согласия бот не спрашивает).
3. **Кто отвечает за данные** — имя контролёра и контакт (GDPR, ст. 13(1)(a)).
4. **Получатели**: провайдер ИИ сервера (у официального — Anthropic), Tavily и Open Food Facts, а также Telegram
   (бот и привязка), сторонние аккаунты на странице сервиса входа (у официального — Google и Яндекс), Google ML Kit
   в сборке `auto` (диагностика, см. [store/data-safety.md](store/data-safety.md)), Apple и Google — когда
   появятся серверные push.
5. **Передача в США** (Anthropic, Tavily) и её основание — решение об адекватности или стандартные договорные
   условия из договора сервиса (ст. 13(1)(f)).
6. **Основания обработки** по целям (ст. 13(1)(c)): договор — дневник; явное согласие — данные о здоровье и
   ИИ; законный интерес — журналы сервера.
7. **Что уходит в ИИ** (так в коде, `internal/agent/tools.go` и `agent.go`): фото еды, чеков и весов со временем
   съёмки, тексты и расшифровки голосовых, текст PDF-чеков, имя из профиля, часовой пояс, нормы дня (с банком
   калорий), съеденное и выпитое за день и норма воды, недавние записи дневника, покупки из чеков. Не уходят:
   e-mail, рост, возраст, пол и сами записи Apple Health и Health Connect; но посчитанные из них числа модель
   видит — тренировка меняет норму дня, а по норме воды (около 33 мл на кг) вес можно оценить.
8. **Голос** не хранится: сервер расшифровывает запись в момент запроса и оставляет только текст
   (`internal/diary/submit.go`). **Места съёмки** в фото нет: оба моста пересохраняют JPEG без метаданных
   (`app/mobile/ios/Bridge/ImageFiles.swift`, `app/mobile/android/app/src/main/kotlin/ru/siriusfrk/hvatit/Images.kt`).

Английская сводка в конце страницы должна говорить то же самое: проверяющие читают по-английски.

**App Privacy и манифест.**

- Ответы App Privacy и манифест `app/mobile/ios/PrivacyInfo.xcprivacy` должны совпадать: таблица — в
  [store/app-privacy.md](store/app-privacy.md). Манифест и ответы совпадают (27.12.2026): история покупок есть, аудио нет — запись не хранится.
- Причины API в манифесте уже есть: FileTimestamp `C617.1`, SystemBootTime `35F9.1`, DiskSpace `E174.1`,
  UserDefaults `CA92.1`. После первой загрузки проверить почту: письмо ITMS-91053 назовёт недостающую
  категорию.
- Согласие на отправку фото и текстов в ИИ (5.1.2(i)) — отдельный экран приложения («Еду распознаёт ИИ»,
  DESIGN.md S03); без него сервер не принимает фото (ADR A16).

### 3.7 Экспортный контроль (шифрование)

Приложение шифрует только TLS, но своим кодом — rustls с aws-lc, а не системным TLS Apple. По таблице Apple
это «industry standard algorithm, not provided within the Apple operating system»: документы США не нужны,
нужна только **французская декларация о шифровании** (ANSSI), и только если приложение продаётся в App Store
во **Франции**. Три честных варианта:

1. **Не распространять во Франции** (Pricing and Availability → снять Францию). Тогда документы не нужны, и
   `ITSAppUsesNonExemptEncryption = NO` в `app/mobile/ios/Info.plist` (так сейчас) соответствует
   определению Apple: шифрование, не требующее документов. В анкете, если App Store Connect её покажет:
   «Standard encryption algorithms instead of, or in addition to, using or accessing the encryption within
   Apple's operating system» → «Not available on the App Store in France».
2. **Подать декларацию** во Францию (формуляр ANSSI на импорт/поставку средств криптографии), загрузить её в
   App Store Connect → App Information → App Encryption Documentation; после проверки Apple даст код:
   `ITSAppUsesNonExemptEncryption = YES` и `ITSEncryptionExportComplianceCode = <код>` в Info.plist.
3. **Системный TLS** вместо rustls: шифрование тогда «within the Apple operating system», и документы не нужны
   ни для одной страны. gRPC при этом не теряется: HTTP/2 и трейлеры делает h2 внутри tonic, а TLS под ним —
   сменный коннектор (`Endpoint::connect_with_connector`). Его можно собрать на Security.framework (crate
   `tokio-native-tls` с ALPN `h2`; его SecureTransport Apple объявила устаревшим) или на Network.framework
   через мост в Swift. Цена — свой коннектор с проверкой сертификатов системой; а чтобы в приложении не
   осталось несистемной криптографии, на системный TLS переходит и `reqwest` в `hz-core` (вход, `auth.rs`):
   `rustls` и aws-lc приходят в iOS-сборку только через tonic и reqwest (`cargo tree -i rustls`).

По умолчанию — вариант 1.

### 3.8 Правила App Review, которые касаются приложения

- **4.8 Login Services.** Если страница сервиса входа показывает кнопки сторонних аккаунтов (Google, Яндекс…),
  Apple требует равноценный вход, который ограничен именем и e-mail и позволяет скрыть e-mail: **Sign in with
  Apple** (провайдер Apple в сервисе входа; нужны Services ID и ключ SIWA, только в платном ADP), либо страницу
  входа для клиента приложения без социальных кнопок. Вход по приглашениям (`HZ_AUTH=local`) и вход только
  паролем этого требования не вызывают.
- **5.1.1(v) Удаление аккаунта.** В самом приложении, как требует Apple: «Настройки» (аватар на экране
  «Сегодня») → «Удалить аккаунт и данные» → удерживать кнопку (DESIGN.md S32, S34). Страница
  `https://<сервер>/delete-account` — для тех, у кого приложения уже нет: там запрос по e-mail,
  который выполняют за 30 дней (такую ссылку требует Google Play). Учётная запись в сервисе входа (при
  `HZ_AUTH=oidc`) — отдельная и при удалении остаётся; политика это говорит прямо. При Sign in with Apple
  удаление аккаунта обязано отзывать токены Apple через REST API.
- **5.1.2(i)** — экран согласия на ИИ с названием провайдера ИИ и оператора сервера (есть). **5.1.3** — данные
  здоровья не для рекламы и не в iCloud (так и есть, сказано в политике). **2.5.1** — HealthKit упомянут в описании.
- **2.1** — демо-аккаунт и работающий сервер на время проверки; **3.2 / 4.2** — приложение, куда новый
  пользователь входит и видит только «заявка на рассмотрении», проверка может счесть «не для широкой
  публики». Демо-аккаунт заранее одобрен; для публичного релиза нужна понятная политика доступа (вопросы).
- **Вход в браузерной сессии** — `ASWebAuthenticationSession`, а не переход в Safari (за переход отклоняют
  по 4.0); так и сделано.

### 3.9 Позже: Universal Links и push

`APPLE_TEAM_ID` в окружении `foodbot api` включает `/.well-known/apple-app-site-association` (ADR, переменные);
в App ID — Associated Domains, в entitlements — `applinks:<сервер>`. Серверные push — ключ APNs
(§ 3.1, п. 8), способность Push Notifications и `aps-environment` в entitlements.

## 4. Google Play

### 4.1 Аккаунт и приложение

1. **Play Console**: play.google.com/console → аккаунт разработчика (25 USD один раз), личный или
   организации (D-U-N-S), проверка личности. Для **личных аккаунтов, созданных после 13.11.2023**, до
   production обязателен закрытый тест (§ 4.5).
2. **Приложение**: Create app → «Хватит жрать», язык по умолчанию — русский (ru-RU), приложение, бесплатное.
   Имя пакета задаёт первый загруженный AAB: `ru.siriusfrk.hvatit` — навсегда.
3. **Статус трейдера (DSA, ЕС)** — Play Console спрашивает его так же, как Apple (§ 3.1, п. 7).

### 4.2 Ключ загрузки и Play App Signing

Google подписывает приложение своим ключом (Play App Signing, для новых приложений обязательно), а мы
подписываем AAB **ключом загрузки**. Потерянный ключ загрузки заменяют через поддержку (Request upload key
reset, нужен `upload_certificate.pem`), ключ приложения у Google не теряется.

```sh
# 1. Пароль из менеджера секретов (сгенерируйте там длинный случайный), только в переменной окружения:
read -rs HZ_PW && export HZ_PW
# 2. Хранилище PKCS12 с ключом RSA 4096 на ~27 лет:
keytool -genkeypair -v -storetype PKCS12 -keystore hvatit-upload.p12 -alias upload \
  -keyalg RSA -keysize 4096 -validity 10000 -dname 'CN=Hvatit Zhrat upload key, C=DE' -storepass:env HZ_PW
# 3. Сертификат (для сброса ключа) и отпечаток:
keytool -export -rfc -keystore hvatit-upload.p12 -alias upload -file upload_certificate.pem -storepass:env HZ_PW
keytool -list -v -keystore hvatit-upload.p12 -alias upload -storepass:env HZ_PW | grep 'SHA256:'
# 4. В менеджер секретов: hvatit-upload.p12 (и его base64: base64 < hvatit-upload.p12 | tr -d '\n'),
#    upload_certificate.pem и отпечаток; затем локальные копии удалить:
unset HZ_PW; rm hvatit-upload.p12 upload_certificate.pem
```

Затем скопировать секреты (§ 2). Gradle читает те же переменные
(`HZ_UPLOAD_KEYSTORE` и пароли, `app/mobile/android/app/build.gradle.kts`), но `release-android.sh` их Gradle не
показывает: тот собирает AAB без подписи, а подписывает скрипт (`jarsigner`), сверяя отпечаток, `versionCode`,
`versionName`, пакет и страницы 16 КБ.

После первого релиза Play Console → Test and release → App integrity покажет **два** сертификата: ключ
приложения (Google) и ключ загрузки. Для App Links в `ANDROID_CERT_SHA256` бэкенда нужен отпечаток **ключа
приложения**, а для APK, раздаваемых мимо Google Play, — ещё и ключа загрузки.

### 4.3 Первый AAB — вручную

API Google Play не умеет создавать приложение: первый AAB загружают руками.

1. GitHub → Actions → **release-android** → Run workflow: flavor `play`, `upload` выключен → в артефактах
   запуска (14 дней) `hvatit-play-<версия>-<номер>.aab`.
2. Play Console → Test and release → Testing → **Internal testing** → Create new release → при первом
   релизе принять Play App Signing (ключ, созданный Google) → загрузить AAB → примечания → Save → Review →
   Start rollout. Тестировщики — список e-mail (до 100).
3. Дальше можно загружать из CI. Пока приложение ни разу не прошло проверку, API принимает только
   черновики: запускать с `status = draft` и завершать релиз в Play Console.

### 4.4 Сервисный аккаунт (Play Developer API)

1. console.cloud.google.com → новый проект (например, `hvatit-play`) → APIs & Services → Enable APIs →
   **Google Play Android Developer API**.
2. IAM & Admin → Service Accounts → Create: `hvatit-play-publisher`, ролей в проекте не нужно → Keys → Add key
   → JSON. (Если создание ключей запрещено политикой организации Google Cloud
   `iam.disableServiceAccountKeyCreation`, её снимают для этого проекта.)
3. Play Console → **Users and permissions** → Invite new users → e-mail сервисного аккаунта → App permissions →
   «Хватит жрать»: Release apps to testing tracks; Release to production, exclude devices, and use Play App
   Signing; Manage testing tracks and edit tester lists → Invite. Права иногда доходят до API за несколько часов.
4. JSON — в менеджер секретов и в GitHub, затем удалить локальный файл:
   ```sh
   jq -c . hvatit-play-publisher.json | gh secret set HZ_PLAY_SERVICE_ACCOUNT_JSON -R "$R"
   rm hvatit-play-publisher.json
   ```

Загрузку делает `r0adkll/upload-google-play` (закреплён по коммиту): AAB, mapping R8, примечания из
`docs/app/store/whatsnew/whatsnew-<язык>` (языки должны быть в карточке приложения).

### 4.5 Закрытое тестирование: 12 тестировщиков × 14 дней

Личный аккаунт, созданный после 13.11.2023, получает доступ к production только после закрытого теста: не
меньше **12 тестировщиков**, подписанных на тест **14 дней подряд**; внутреннее тестирование не считается.
Затем Dashboard → Apply for production (анкета о тестировании). Трек закрытого теста в API по умолчанию
называется `alpha` (input `track = closed`); свой трек — в переменной `HZ_PLAY_CLOSED_TRACK`. Для приложения
«для своих» закрытый тест можно и не покидать — см. вопросы.

### 4.6 «Содержание приложения» (Policy → App content)

| Раздел | Ответ |
|---|---|
| Политика конфиденциальности | `https://<сервер>/privacy` |
| Доступ к приложению | ограничен входом → инструкция и демо-аккаунт из [store/review-notes.md](store/review-notes.md) |
| Реклама | нет |
| Рекламный идентификатор | не используется |
| Возрастной рейтинг | анкета IARC: насилия, азартных игр, общения пользователей нет |
| Целевая аудитория | 18+ (дневник питания и подсчёт калорий — не для детей) |
| Приложение новостей, госприложение, финансовые функции, COVID-19 | нет |
| Безопасность данных | [store/data-safety.md](store/data-safety.md); ссылка на удаление: `https://<сервер>/delete-account` (страница запроса на удаление) |
| Health apps / Health Connect | категории «Питание», «Вес», «Активность»; по каждому разрешению — зачем (ниже) |
| Разрешения на фото и видео | только для flavor `auto` (ниже) |
| Сервисы переднего плана | не используются: общее разрешение `FOREGROUND_SERVICE` в собранном манифесте приносит WorkManager, типов FGS (`FOREGROUND_SERVICE_*`) нет, декларация не нужна |

**Health Connect.** Разрешения в манифесте: запись `Nutrition` и `Hydration`; чтение `Weight`, `Exercise`,
`Steps`, `ActiveCaloriesBurned`, `Distance`; фоновое чтение (`READ_HEALTH_DATA_IN_BACKGROUND`) — для синхронизации
тренировок, шагов и веса, пока приложение закрыто (нормы дня и банк калорий). Обоснования: питание и вода —
подтверждённые приёмы пищи и выпитая вода из дневника; вес — обновление нормы калорий и график прогресса;
тренировки, дистанция и активные калории — уменьшение калорийного «долга» за день; шаги — показ дневной
активности. Экран обоснования с политикой — `HealthRationaleActivity`. Подать до первого закрытого теста:
рассмотрение идёт до нескольких дней, а релиз с разрешениями Health Connect до одобрения может быть отклонён.

**Фото (`auto`).** В Google Play `READ_MEDIA_IMAGES` разрешён только приложениям, которым широкий доступ к
медиатеке нужен как основная функция; остальным — Photo Picker. Сборка `play` разрешений на фото не
просит и декларации не требует. Для `auto` основная функция — автоматический дневник: новые фото еды
находятся в фоне сами, Photo Picker этого не может; одобрение не гарантировано. Иначе `auto` раздаётся APK
мимо магазина (release-android с flavor `auto` прикладывает подписанный APK) — вопрос владельцу. Учтите
проверку разработчиков Android, которую Google вводит с 2026 года (сначала в нескольких странах, затем
везде): на сертифицированные телефоны можно будет ставить APK только проверенного разработчика с
зарегистрированным пакетом. Аккаунт Play Console для этого подходит; для раздачи «своим» Google объявлял и
бесплатный вариант с ограничением по числу устройств.

### 4.7 Выпуск и продвижение

1. GitHub → Actions → **release-android** → flavor `play`, track `internal`, status `completed` → Run.
2. Проверить на телефоне (Play Store → внутреннее тестирование): вход, согласие, фото, черновик, Health
   Connect, уведомления, удаление аккаунта.
3. Дальше — либо Play Console → Promote release (internal → closed → production) той же сборкой, либо новый
   запуск с `track = closed` / `production`. Для production можно постепенно: `rollout = 0.2` (статус
   `inProgress`), остальное — в Play Console.

## 5. Релиз целиком

1. Поднять версию в `app/Cargo.toml`, `cargo update --workspace`, при необходимости — тексты «Что нового» в
   `docs/app/store/listing-*.md` и `docs/app/store/whatsnew/`; PR → `master`.
2. `git tag vX.Y.Z && git push origin vX.Y.Z` → сборка для симулятора (ios.yml).
3. release-ios (`xcode`) и release-android (`play`, `internal`) с ветки `master` или с тега.
4. Тест на телефонах: TestFlight и внутреннее тестирование.
5. Внешний TestFlight / закрытый тест → App Store (Submit for Review) / production.

## 6. Без CI, со своего Mac

Скрипты те же, что в workflow, и читают ключи и `HZ_SERVER` из тех же переменных окружения, что и секреты и
переменные GitHub (§ 2): передайте их только дочернему процессу — менеджером секретов, который умеет запускать
команду с переменными (`op run`, `bw`, `pass` в подоболочке), а не через `export` в истории оболочки:

```sh
# iOS (Xcode 27, brew install xcodegen): APPLE_TEAM_ID, ASC_KEY_ID, ASC_ISSUER_ID, ASC_KEY_P8_BASE64, HZ_SERVER
HZ_BUILD_NUMBER=<следующий> app/mobile/release-ios.sh --upload xcode
# Android (JDK 17+, Android SDK, NDK 29, cargo install --locked cargo-ndk --version 4.1.2):
# HZ_UPLOAD_KEYSTORE_BASE64, HZ_UPLOAD_KEYSTORE_PASSWORD, HZ_PLAY_SERVICE_ACCOUNT_JSON, HZ_SERVER
HZ_BUILD_NUMBER=<следующий> app/mobile/release-android.sh --flavor play
# flavor auto (автопоиск; тексты и декларация: store/play-auto.md), с APK для проверки на телефоне. Поиск проверяйте
# именно на этом APK: отладочная сборка не сжимается R8 и не покажет, что он вырезал нужное ML Kit:
HZ_BUILD_NUMBER=<следующий> app/mobile/release-android.sh --flavor auto --apk
```

`release-ios.sh env-template` и `release-android.sh env-template` печатают заготовку файла для
`op run --env-file` (1Password): впишите свои хранилище, элементы и сервер и держите файл вне репозитория.
`make release-ios` и `make release-android` запускают те же скрипты с `HZ_SERVER` из `private/local.mk`, если
он есть (приватный оверлей форка).

Результаты — в `app/mobile/ios/build/release/` и `app/mobile/android/build/release/` (не в git). Без ключей
скрипты отказываются запускаться и печатают, откуда их взять; без `HZ_SERVER` (или `HZ_ALLOW_NO_SERVER=1`) —
тоже, а сервер, зашитый в сборку, печатают первой строкой. Библиотеку Rust скрипты
всегда собирают сами и ничего готового не берут: в `jniLibs` после `build-android.sh` лежит debug-сборка, а
старая библиотека могла быть собрана с другим `HZ_SERVER`. Повторный запуск всё равно быстрый — cargo
пересобирает только изменённое (и сам замечает другой `HZ_SERVER`). Проверка готовой сборки на страницы 16 КБ
без ключей: `app/mobile/release-android.sh verify-16k <файл .apk|.aab|.so>`.

## 7. Если что-то пошло не так

| Симптом | Причина и что делать |
|---|---|
| release-* зелёный, но ничего не собрал | нет секретов: уведомление в запуске перечисляет, каких |
| iOS: «No profiles for 'ru.siriusfrk.hvatit' were found», «Cloud signing permission error» | ключ API не Admin; нет ни одного устройства в Devices; App ID не создан |
| iOS: «The bundle version must be higher than the previously uploaded version» | номер уже был: поднять `HZ_BUILD_OFFSET` |
| iOS: письмо ITMS-91053 / ITMS-90683 | манифест конфиденциальности / строка назначения в `Info.plist` |
| Android: «Version code N has already been used» | поднять `HZ_BUILD_OFFSET` |
| Android: «The Android App Bundle was not signed» или «signed with the wrong key» | не тот ключ загрузки: проверить отпечаток в Play Console → App integrity |
| Android: «Package not found» / «The caller does not have permission» | первый AAB ещё не загружен руками; сервисный аккаунт не приглашён или права ещё не дошли |
| Android: «Only releases with status draft may be created on draft app» | приложение ещё не публиковалось: `status = draft` |
| `verify-16k` FAIL | библиотека собрана без флагов `app/.cargo/config.toml` (мешает `RUSTFLAGS`) или старым NDK |
| CI: `--locked` и `Cargo.lock needs to be updated` | после правки зависимостей или версии не закоммичен `app/Cargo.lock` |

## 8. Сколько стоит CI

В публичном репозитории стандартные раннеры GitHub бесплатны. В приватном: Linux — около 0,006 USD за минуту, macOS
— около 0,062 (в 10 раз дороже), в бесплатный тариф входит 12 USD в месяц (Pro — 18). Оценка: backend 4 минуты, app
10–25 минут (Linux); ios.yml 15–30 минут и release-ios 25–45 минут (macOS, 1–3 USD за запуск). Поэтому macOS только
вручную и на тегах, у job'ов жёсткий `timeout-minutes`. Лимит — Settings → Billing → Budgets. Бесплатны только
собственные задания Dependabot, а CI его еженедельных pull request'ов (backend.yml, app.yml) — обычные запуски, они
тратят те же минуты.

**Хранилище артефактов** — 500 МБ на Free (1 ГБ на Pro, 2 ГБ на Team), одно на весь аккаунт: общее с GitHub
Packages и всеми приватными репозиториями владельца, считается по часам в среднем за месяц. Когда оно
кончилось, без способа оплаты загрузка артефактов блокируется и job краснеет; со способом оплаты сверх него —
0,25 USD за ГБ в месяц. Поэтому:

- debug-APK из app.yml (пара — около 60 МБ: библиотека Rust без оптимизаций) сохраняются только у запуска
  вручную (Actions → app → Run workflow, можно на ветке PR) и живут 3 дня; push и PR их собирают и проверяют,
  но не хранят;
- релизные артефакты (AAB около 30 МБ и карта R8 около 10 МБ, у `auto` ещё APK около 35 МБ; .ipa) живут
  14 дней: этого хватает, чтобы загрузить первый AAB вручную, а каждую загруженную сборку хранят сами
  магазины. Если хранилище кончилось, загрузка в Google Play и TestFlight всё равно проходит (копия-артефакт
  там `continue-on-error`); запуск без загрузки, где артефакт и есть результат, тогда краснеет;
- сборка для симулятора — 3 дня, журналы распространения iOS после сбоя — 7.

```sh
R=<владелец>/<репозиторий>
gh api "repos/$R/actions/artifacts" --paginate -q '.artifacts[] | [.id, .name, .size_in_bytes, .expires_at] | @tsv'
gh api -X DELETE "repos/$R/actions/artifacts/<id>"
```

Кэши Rust (по 1–2,5 ГБ на цель) — отдельный лимит, 10 ГБ на репозиторий: `gh cache list -R "$R"`, лишнее —
`gh cache delete`.
