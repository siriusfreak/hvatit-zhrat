# «Хватит жрать» на Coolify

*English: [deploy-coolify.en.md](deploy-coolify.en.md).*

[Coolify](https://coolify.io) — панель для своего сервера: ставит приложения из Docker Compose, сама получает
сертификаты Let's Encrypt, показывает журналы и делает резервные копии. Здесь — как поставить на неё сервер
«Хватит жрать» мышкой (разделы 1–8) или одной командой через API (раздел 15). Общие вещи — режимы входа, ИИ, фото,
обязанности оператора — описаны в [selfhost.md](selfhost.md); этот документ ссылается на него, а не повторяет.

- [1. Что получится](#1-что-получится)
- [2. Что понадобится](#2-что-понадобится)
- [3. Установка Coolify](#3-установка-coolify)
- [4. Стек в Coolify](#4-стек-в-coolify)
- [5. Таймаут прокси](#5-таймаут-прокси)
- [6. Запуск и проверка](#6-запуск-и-проверка)
- [7. Первый администратор](#7-первый-администратор)
- [8. Приложение и люди](#8-приложение-и-люди)
- [9. Резервные копии](#9-резервные-копии)
- [10. Обновление и откат](#10-обновление-и-откат)
- [11. Журналы](#11-журналы)
- [12. Вход через OpenID Connect](#12-вход-через-openid-connect)
- [13. Telegram-бот](#13-telegram-бот)
- [14. Фото в S3](#14-фото-в-s3)
- [15. Через API: deploy-api.sh](#15-через-api-deploy-apish)
- [16. Если что-то не работает](#16-если-что-то-не-работает)
- [17. Безопасность](#17-безопасность)
- [18. Удаление стека](#18-удаление-стека)

## 1. Что получится

Один стек Coolify из файла [deploy/coolify/docker-compose.yml](../deploy/coolify/docker-compose.yml):

| Компонент | Что делает |
|---|---|
| `api` | сервер приложения (`foodbot api`): gRPC для приложения на порту 9090, страницы сайта на 8080 (стартовая, `/privacy`, приглашения, `/healthz`), фоновые воркеры, которые делают из фото черновики приёмов пищи |
| `postgres` | PostgreSQL 16, том `hvatit-postgres`; пользователя и пароль Coolify создаёт сам |
| `photos-init` | одноразовый: отдаёт папку фото пользователю программы и завершается |

Фото лежат на томе `hvatit-photos` (или в бакете S3, раздел 14). Наружу смотрит только прокси Coolify (Traefik):
одно имя, `https://food.example.org`, для страниц и для gRPC. Telegram-бот необязателен (раздел 13).

## 2. Что понадобится

- **Сервер с публичным IP-адресом**: Linux (Ubuntu или Debian LTS), x86-64 или arm64, от 2 ядер, 4 ГБ памяти и
  20 ГБ диска. Самому Coolify нужно 2 ядра и 2 ГБ, сервер «Хватит жрать» добавляет немного. Фото занимают около 1 ГБ в
  год на человека.
- **Имя**: домен или поддомен с записью A (и AAAA, если есть IPv6) на этот сервер. Дальше — `food.example.org`.
- **Открытые порты 80 и 443** (TCP, и 443/UDP для HTTP/3): через 80 Let's Encrypt проверяет имя.
- **Coolify 4.x**. Этот документ проверен на 4.7.13.
- **ИИ**: ключ Anthropic (Claude) или OpenAI-совместимый сервер (OpenAI, OpenRouter, vLLM, Ollama), см.
  [selfhost.md, раздел 5](selfhost.md#5-ии). Чтобы просто посмотреть, можно без ИИ: `HZ_FAKE_AGENT=1`.
- **Приложение** на телефоне — из App Store или Google Play.

## 3. Установка Coolify

Если Coolify уже есть, переходите к разделу 4. На чистом сервере, от root:

```bash
curl -fsSL https://cdn.coollabs.io/coolify/install.sh | bash
```

Скрипт ставит Docker, SSH-сервер и Coolify. Сразу после него откройте `http://<IP сервера>:8000` и создайте
учётную запись администратора: пока её нет, регистрироваться может кто угодно.

**Порты.** В файрволе провайдера (не в `ufw`: порты Docker обходят его правила):

| Порт | Кому |
|---|---|
| 80, 443, 443/UDP | всем: сайты и приложение |
| 22 | вам: SSH |
| 8000, 6001, 6002 | только вам: панель Coolify, её realtime и терминал. Лучше — дать панели своё имя с HTTPS (**Settings → General** → URL) и закрыть 8000 |
| 8080 | никому: это панель Traefik, контейнер прокси публикует его на сервере |

Сохраните отдельно файл `/data/coolify/source/.env`: в нём `APP_KEY`, без которого не расшифровать базу
Coolify при восстановлении.

## 4. Стек в Coolify

1. **Projects → New project**: имя, например `hvatit`. У нового проекта есть окружение `production`; откройте его.
2. **New resource** → в разделе Applications карточка **Docker Compose** («Deploy a multi-container application
   using a Docker Compose file, without a Git repository»; в старых версиях — «Docker Compose Empty»). Если
   серверов или сетей несколько, Coolify спросит, куда (Select a server, Select a destination).
3. В поле **Docker Compose file** вставьте целиком [deploy/coolify/docker-compose.yml](../deploy/coolify/docker-compose.yml).
   В нём замените строку

   ```yaml
         - 'traefik.http.routers.hvatit-grpc.rule=PathPrefix(`/hvatit.v1.`)'
   ```

   на строку с вашим доменом:

   ```yaml
         - 'traefik.http.routers.hvatit-grpc.rule=Host(`food.example.org`) && PathPrefix(`/hvatit.v1.`)'
   ```

   Без имени API приложения отвечает и на всех остальных сайтах этого сервера. Нажмите **Create service**.
4. **Domains** (меню стека слева) → строка компонента `api` → в окне Domain settings: Protocol `https`, имя
   `food.example.org`, порт `8080` (или пусто: стек и так говорит Coolify про 8080) → **Save**. Coolify мог
   подставить сгенерированное имя вида `http://api-….sslip.io` — замените его своим. Имя должно быть одно: из
   него получается `PUBLIC_BASE_URL`, адрес в ссылках-приглашениях. Если компонента нет в списке — **Add domain**,
   Service application `api`.
5. **Environment Variables**. Coolify уже создал `SERVICE_USER_POSTGRES` и `SERVICE_PASSWORD_POSTGRES` — не
   трогайте их. Заполните:

   | Переменная | Что |
   |---|---|
   | `ANTHROPIC_API_KEY` | ключ Claude. Или вместо него `LLM_PROVIDER=openai`, `OPENAI_BASE_URL`, `OPENAI_API_KEY`, `OPENAI_MODEL` (и, если нужно, `OPENAI_VISION_MODEL`, `OPENAI_PROVIDER_NAME`). Или `HZ_FAKE_AGENT=1` для пробы. Без одного из них `api` не запустится |
   | `SITE_OPERATOR_NAME` | кто отвечает за данные людей, например «Иван Иванов» ([selfhost.md, раздел 10](selfhost.md#10-оператор-и-данные-людей)) |
   | `SUPPORT_CONTACT` | e-mail или адрес страницы для вопросов и удаления данных |
   | `DATA_LOCATION` | страна сервера, например «Германия» |

   Необязательные: `INSTANCE_NAME` (имя сервера на экране входа), `LOG_RETENTION` и `BACKUP_RETENTION` (сроки для
   политики конфиденциальности; журналы Docker в Coolify — до 3 × 10 МБ на контейнер), `TAVILY_API_KEY` (поиск в
   интернете), `WHISPER_*` (голосовые), `CLAUDE_*` (свои модели). Остальные оставьте как есть: `HZ_AUTH=local`
   (приглашения), `STORAGE_BACKEND=fs` (фото на томе), `HVATIT_VERSION` (версия сервера). Полный список и смысл —
   [configs/.env.example](../configs/.env.example). Настройку, которой нет в списке стека (например, `OIDC_SCOPES`),
   добавьте кнопкой **Add**: Coolify передаёт все переменные стека его контейнерам.

   **Секреты заприте**: у `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `TAVILY_API_KEY`, `WHISPER_API_KEY`, `S3_*_KEY`,
   `TELEGRAM_TOKEN` — **Lock** у переменной → подтвердить. Запертое значение больше не показывается ни в панели, ни
   в API; заменить его можно, открыть — нет.

## 5. Таймаут прокси

Traefik в Coolify по умолчанию обрывает запрос, тело которого идёт дольше 60 секунд, с ошибкой 504. Фото на 3–8 МБ
с телефона на слабом мобильном интернете — как раз такой запрос. Поднимите таймаут до 300 секунд. Это настройка
сервера, а не стека: она действует на все сайты этого сервера, а перезапуск прокси прерывает их все на время до 40
секунд. Сделайте это сейчас, до людей, или в тихое время.

1. **Servers** → ваш сервер → **Proxy** → **Configuration**.
2. В файле конфигурации, в списке `command:` у `traefik`, после строки `- '--entrypoints.https.address=:443'`
   добавьте строку с тем же отступом:

   ```yaml
         - '--entrypoints.https.transport.respondingTimeouts.readTimeout=300s'
   ```

3. **Save changes** → появится «Your configuration changed, please restart the proxy.» → **Restart Proxy** →
   подтвердить.

Почему 300, а не 0 (без ограничения): у самого сервера на тело запроса свои сроки — до 3 минут на большие
загрузки, — а другим сайтам сервера защита от медленных клиентов остаётся. **Reset configuration** на той же
странице вернёт конфигурацию Coolify по умолчанию — и эту строку придётся добавить снова.

## 6. Запуск и проверка

**Deploy** (вверху страницы стека). Coolify скачает образы и запустит `postgres`, `photos-init`, `api`. Через
полминуты-минуту у стека статус Running и проверка здоровья Healthy. Первые секунды после каждого запуска сайт отвечает 503: прокси ждёт,
пока `api` пройдёт проверку здоровья.

Когда стек уже работает, на месте этой кнопки — **Restart** (в широком окне — **Restart current version**). Её и
нажимайте после каждого изменения переменных или compose-файла: Coolify перечитает настройки, сначала скачает новый
образ (не получится — старые контейнеры так и работают), потом пересоздаст стек. Сайт недоступен около 10 секунд.

Проверка с любого компьютера:

```bash
curl -sI --http2 https://food.example.org/healthz      # HTTP/2 200
```

В браузере: `https://food.example.org` — стартовая страница, `https://food.example.org/privacy` — политика с вашими
данными оператора.

gRPC — из копии репозитория, [grpcurl](https://github.com/fullstorydev/grpcurl):

```bash
git clone https://github.com/siriusfreak/hvatit-zhrat.git && cd hvatit-zhrat
grpcurl -import-path proto -proto hvatit/v1/account.proto \
  food.example.org:443 hvatit.v1.AuthService/GetServerInfo
```

В ответе — версия сервера, имя и способ входа. Ошибка `unexpected content-type "text/plain…"` значит, что gRPC
попал на страницы, а не на порт 9090 (раздел 16).

## 7. Первый администратор

При `HZ_AUTH=local` людей впускают одноразовые приглашения ([selfhost.md, раздел 3](selfhost.md#3-первый-администратор-и-приглашения)).
Первое делает оператор:

1. **Terminal** (меню стека) → «Choose a container to start a session» → `api`.
2. Наберите:

   ```bash
   foodbot invite --admin --ttl 1h
   ```

Команда печатает код `XXXX-XXXX-XXXX` и ссылку `https://food.example.org/join#code=…`. Код — это вход в аккаунт
администратора: используйте его сразу (раздел 8), не пересылайте и не оставляйте в скриншотах. Действует один раз и
один час (`--ttl`, до `720h`; без него — 7 дней); если мог утечь — отзовите его в приложении и сделайте новый.
Терминал — способ лучше: в Coolify от него ничего не остаётся.

Без терминала (у вашей роли в Coolify его нет): **Scheduled Tasks** → **Add task** → Name `invite`, Schedule
`0 0 1 1 *`, Command `foodbot invite --admin --ttl 1h`, Container `api` → сохранить → открыть задачу →
**Execute now** → вывод в списке выполнений. После этого удалите задачу. Её вывод с кодом виден всем, кто может
менять стек, и токенам API с `read:sensitive`, и остаётся в базе Coolify даже после удаления задачи. Поэтому
используйте код сразу: использованный код больше не действует.

## 8. Приложение и люди

1. В приложении на экране входа — «Сервер: … · Сменить».
2. «Свой сервер»: `food.example.org` (или вставьте ссылку-приглашение целиком) → «Проверить»: карточка с именем
   сервера, способом входа и оператором.
3. «Подключиться» → «Войти по приглашению» → код и имя.

Или откройте ссылку `https://food.example.org/join#code=…` на телефоне с приложением: сервер и код подставятся сами.

Остальных зовёт администратор из приложения: «Настройки» → «Админ: люди и объявления» → «Пригласить». Подробно —
[selfhost.md, разделы 3 и 9](selfhost.md#9-подключение-приложения).

## 9. Резервные копии

Копировать нужно базу и фото. Пароли — в Coolify (его база и `/data/coolify/source/.env`).

- **База.** **Backups** (меню стека) → **Add backup** → **Database backup** → Database `postgres`, Frequency, например
  `0 3 * * *` → сохранить. Coolify делает `pg_dump` в `/data/coolify/backups/` на сервере и, если задано
  хранилище S3, копирует туда (хранилища — **Integrations → Storage**). Там же сколько копий хранить, **Back up now** и
  **Import backup** для восстановления.
- **Фото** (`STORAGE_BACKEND=fs`). **Backups** → **Add backup** → **Storage backup** → Backup target — том
  `hvatit-photos`, Frequency → сохранить. В списке том виден дважды, у Api и у Photos Init: это один и тот же том,
  подойдёт любой. Это архив тома (`.tar.gz` в `/data/coolify/backups/volumes/`); копия в S3 — так же.

Копии должны жить на другой машине (S3), и восстановление стоит попробовать заранее. Сроки хранения — те, что
названы в `BACKUP_RETENTION`.

Coolify эти копии не шифрует: дампы и архивы — это дневники, фото и данные о здоровье людей в открытом виде. Берите
закрытый бакет с шифрованием на стороне хранилища, дайте ему отдельный ключ доступа, которым пользуется только
Coolify, и пускайте к `/data/coolify/backups/` на сервере только администраторов.

## 10. Обновление и откат

Сначала — свежая копия базы: **Backups** → строка базы → **Back up now**. Схема базы обновляется сама при старте
новой версии и назад не откатывается.

1. **Environment Variables** → `HVATIT_VERSION` → новый тег (список — в Releases репозитория и у образа
   `ghcr.io/siriusfreak/hvatit-zhrat`) → сохранить. `HVATIT_IMAGE` (форк или другой реестр) здесь — репозиторий без
   тега, не как в `deploy/compose`: `ghcr.io/<owner>/hvatit-zhrat`, а не `…:1.2.0`.
2. **Restart** (раздел 6).

Coolify пересоздаёт весь стек, PostgreSQL тоже: около 10 секунд приложение видит «сервер недоступен» и
переподключается само. Сессии устройств, дневник и фото остаются. На остановку Coolify даёт каждому контейнеру 30
секунд; черновик приёма пищи, который сервер в это время делал, будет сделан заново чуть позже.

Проверьте, что работает новая версия: `GetServerInfo` (раздел 6) показывает новый тег в `serverVersion`. Если там
прежний, Coolify не смог скачать образ (ошибка в теге) и оставил старые контейнеры: смотрите журнал последнего
развёртывания стека.

**Откат**: прежний тег в `HVATIT_VERSION` → **Restart**. Если новая версия уже обновила схему базы, старая с ней может не
работать: тогда сначала восстановите копию, сделанную перед обновлением (**Import backup**), потом прежний тег.

Новая major-версия PostgreSQL (16 → 17) старые файлы базы не откроет: дамп, новый том, восстановление
([selfhost.md, раздел 8](selfhost.md#8-резервные-копии-и-обновления)). Тег `postgres:16-alpine` в стеке не меняйте без этого.

## 11. Журналы

**Runtime Logs** в меню стека — по блоку на каждый контейнер (`api`, `postgres`, …): поток в реальном времени,
поиск, выгрузка. Журнал
сервера — JSON, строка на событие; содержимое дневников в него не пишется. Docker хранит до 3 × 10 МБ на контейнер
(настройка установщика Coolify).

## 12. Вход через OpenID Connect

Если у вас есть Keycloak, Authentik или Zitadel, вместо приглашений можно впускать через него. Клиент в сервисе
входа — публичный, PKCE, redirect `ru.siriusfrk.hvatit:/oauth2/callback`; пошагово для каждого —
[selfhost.md, раздел 4](selfhost.md#4-вход-через-openid-connect). В **Environment Variables**:

```bash
HZ_AUTH=oidc
OIDC_ISSUER=https://id.example.org/realms/<realm>    # Authentik: …/application/o/<slug>/, Zitadel: https://<instance>
OIDC_CLIENT_ID=hvatit
OIDC_ROLES_CLAIM=realm_access.roles                  # Authentik: groups, Zitadel: urn:zitadel:iam:org:project:roles
OIDC_AUDIENCE=                                       # Zitadel: client id или id проекта
```

Потом **Restart**. Новые аккаунты ждут одобрения администратора, если у токена нет роли `OIDC_APPROVE_ROLE`
(по умолчанию `hvatit`); `OIDC_ADMIN_ROLE` (`hvatit-admin`) делает администратором.

## 13. Telegram-бот

Бот ведёт тот же дневник в Telegram и выдаёт ключ импорта дневника в приложение
([selfhost.md, раздел 7](selfhost.md#7-telegram-бот-и-импорт-дневника)).

1. **General** (меню стека) → **Edit Compose file** → допишите в конец файла
   [deploy/coolify/bot.yml](../deploy/coolify/bot.yml) как есть, с отступом в два пробела (`services:` — единственный
   раздел файла, поэтому конец файла — это его конец) → **Save changes**.
2. **Environment Variables**: `TELEGRAM_TOKEN` (от @BotFather; заприте), `TELEGRAM_ADMIN_USERS` (Telegram id
   администраторов бота), `TELEGRAM_BOT_USERNAME` (без @).
3. **Restart**.

Бот работает только с настоящей моделью ИИ и всегда один на токен. Пока `TELEGRAM_TOKEN` пуст, Coolify стек не
запустит: в меню стека будет только серая «Deploy (missing required env vars)», а запуск через API кончится ошибкой
`required variable TELEGRAM_TOKEN is missing a value` (работающие контейнеры при этом не трогаются). У бота нет
проверки здоровья, поэтому у стека с ботом здоровье — Not configured (в API статус `running:unknown`), это нормально.

Убрать бота: удалите его блок в **Edit Compose file** → **Save changes**; компонент `bot` после этого остаётся в
списке стека — откройте его → **Delete** (ввести имя, Bot) → **Restart**.

## 14. Фото в S3

Для бакета вместо тома (AWS S3, Backblaze B2, Garage, MinIO) в **Environment Variables**:

```bash
STORAGE_BACKEND=s3
S3_ENDPOINT=https://s3.eu-central-1.amazonaws.com   # или host:port
S3_ACCESS_KEY=…                                     # заприте
S3_SECRET_KEY=…                                     # заприте
S3_BUCKET=hvatit                                    # сервер создаст его сам, если ключу можно
S3_REGION=eu-central-1
```

Потом **Restart**. Фото, которые уже лежат на томе, сами не переедут: остановите стек и скопируйте файлы тома в бакет
(`rclone`, `mc mirror`; ключи объектов те же), потом запустите. MinIO по HTTP или с самоподписанным сертификатом
требует ещё `S3_USE_SSL=false` или `S3_INSECURE_TLS=true`.

Том `hvatit-photos` останется, `photos-init` его по-прежнему готовит. Он может так и остаться, пустым. Чтобы удалить
его, когда всё уже в бакете, — по порядку (иначе Coolify не даст):

1. **Backups** → удалите Storage backup тома `hvatit-photos`, если он есть.
2. **General** → **Edit Compose file**: уберите строку `- 'hvatit-photos:/data'` у `api` (и у `bot`), весь сервис
   `photos-init` и пункты `photos-init:` в `depends_on` → **Save changes** → **Restart**.
3. **Persistent Storage** → том → **Delete**; отметьте удаление тома Docker, если его файлы тоже не нужны.

## 15. Через API: deploy-api.sh

[deploy/coolify/deploy-api.sh](../deploy/coolify/deploy-api.sh) делает разделы 4–7 одной командой: проект и
окружение (найдёт или создаст), стек из того же `docker-compose.yml`, домен, переменные (секреты — запертыми),
по желанию таймаут прокси, запуск, ожидание, пока стек здоров, и приглашение первого администратора. Нужны bash, curl,
jq и base64 (Linux или macOS).

1. В Coolify: **Settings → Advanced** → API and MCP → **API access**: Enabled; в **Allowed IPs** — адрес, с
   которого будете запускать.
2. **Keys & Tokens → API Tokens → New token**: Description, права Root (или Read, Read sensitive data, Write, Deploy и
   Delete), Resources: All resources in the team → **Create token**. Токен показывается один раз. Без Delete скрипт не
   сможет удалить свою задачу с приглашением; токен, ограниченный проектами, не видит сервер.
3. Настройки — в файл с правами 600 в домашнем каталоге, вне копии репозитория (те же имена, что в разделе 4):

   ```bash
   install -m 600 /dev/null ~/hvatit.env
   $EDITOR ~/hvatit.env     # ANTHROPIC_API_KEY=…, SITE_OPERATOR_NAME=…, SUPPORT_CONTACT=…, DATA_LOCATION=…
   ```

4. Запуск из копии репозитория:

   ```bash
   git clone https://github.com/siriusfreak/hvatit-zhrat.git
   cd hvatit-zhrat/deploy/coolify
   export COOLIFY_URL=https://coolify.example.org DOMAIN=food.example.org
   read -rs COOLIFY_TOKEN && export COOLIFY_TOKEN     # вставить токен, Enter: в историю не попадёт
   ./deploy-api.sh --env-file ~/hvatit.env --proxy-timeout ask --admin-invite ~/hvatit-invite.txt
   ```

Свой домен в правило gRPC скрипт подставит сам (раздел 4, шаг 3). Если он пишет «Coolify has not started the stack»,
развёртывание упало раньше, чем запустился хоть один контейнер (образ не скачивается, не хватает переменной):
откройте **Projects** → проект → стек → журнал последнего развёртывания, устраните причину, нажмите **Deploy**, потом
сделайте приглашение, как в разделе 7. Или удалите стек (раздел 18) и запустите скрипт снова: занятое имя он не
примет.

Полезные параметры (`--help` — все): `--project`/`--project-uuid`, `--environment`, `--server-uuid` (если серверов
несколько), `--name` (имя стека), `--bot`, `--version TAG`, `--cert-resolver none` (без Let's Encrypt: для проверок
или своих сертификатов), `--proxy-timeout yes|no|ask`, `--no-start`. Скрипт не печатает секретов и не передаёт их в
командной строке; приглашение пишет только в указанный файл (права 600). После этого выключите API
(**API access**: Disabled) или оставьте доступ только своему адресу.

Скрипт только создаёт стек: если стек с таким именем есть, он остановится, а занятый другим ресурсом домен Coolify не
даст (HTTP 409). Обновление через API — два запроса, как в разделе 10 (`<uuid>` — стека: из вывода скрипта или из его
адреса в Coolify):

```bash
auth() { printf 'Authorization: Bearer %s\n' "$COOLIFY_TOKEN"; }   # токен не попадёт в командную строку
curl -sS -X PATCH -H @<(auth) -H 'Content-Type: application/json' \
  -d '{"key":"HVATIT_VERSION","value":"1.2.0","is_literal":true}' "$COOLIFY_URL/api/v1/services/<uuid>/envs"
curl -sS -X POST -H @<(auth) "$COOLIFY_URL/api/v1/services/<uuid>/restart"
```

Вместо `1.2.0` — настоящий тег выпуска. Перезапуск отвечает только «queued»; проверьте, что работает новая версия
(из копии репозитория):

```bash
grpcurl -import-path ../../proto -proto hvatit/v1/account.proto \
  food.example.org:443 hvatit.v1.AuthService/GetServerInfo    # serverVersion: новый тег
```

Если версия прежняя, образ не скачался: смотрите журнал последнего развёртывания стека в Coolify.

## 16. Если что-то не работает

| Что видно | Что проверить |
|---|---|
| Приложение: «это не сервер «Хватит жрать»», grpcurl: `unexpected content-type "text/plain"` | gRPC попадает на страницы (8080). У `api` должны быть все метки `traefik.http.routers.hvatit-grpc.*` из файла, с `priority=1000`: без неё правило Coolify длиннее и выигрывает. Вставляли стек не целиком? **Edit Compose file** |
| Фото с телефона на слабом интернете не доходят: приложение пишет «Нет связи — догружу, когда появится» и пробует снова без толку; gRPC `UNAVAILABLE`, HTTP 504 ровно через 60 секунд | таймаут прокси (раздел 5) |
| Сайт отвечает 503, приложение — «сервер недоступен» (gRPC `UNAVAILABLE`) | `api` ещё не прошёл проверку здоровья или падает: **Runtime Logs**, блок `api` |
| После **Deploy** стек остаётся Exited, Runtime Logs пусты; deploy-api.sh: «Coolify has not started the stack» | развёртывание упало до запуска контейнеров: журнал последнего развёртывания стека (образ или тег не скачивается, не хватает переменной). Исправить → **Deploy**; потом раздел 7 |
| После обновления `GetServerInfo` показывает прежнюю версию | новый тег не скачался, старые контейнеры так и работают: журнал последнего развёртывания, тег в `HVATIT_VERSION` |
| В журнале `api`: `no AI model is configured` / `LLM_PROVIDER=anthropic needs ANTHROPIC_API_KEY` | ключ ИИ или `HZ_FAKE_AGENT=1` (раздел 4) |
| В журнале `api`: `OIDC_ISSUER is required` | `HZ_AUTH=local` или настройки OIDC (раздел 12) |
| `api` пишет `permission denied` про `/data/photos` | `photos-init` не отработал: он должен быть в стеке, `api` ждёт его завершения |
| Браузер: сертификат «TRAEFIK DEFAULT CERT» | Let's Encrypt не выдал сертификат: запись A/AAAA, порт 80 снаружи, в домене `https://`; **Servers → сервер → Proxy → Logs** |
| Приложение: «сертификат не подтверждён» | то же: приложение доверяет только публичным центрам сертификации |
| Ссылки-приглашения ведут на `sslip.io` или на `:8080` | в **Domains** у `api` ваше имя и одно; потом **Restart** (адрес берётся при запуске) |
| В журнале запуска много строк `The "…" variable is not set. Defaulting to a blank string.` | так и должно быть: это необязательные настройки стека, оставленные пустыми |
| Второй стек «Хватит жрать» на том же сервере путает gRPC | см. ниже |

**Второй стек на одном сервере** (например, проверочный рядом с основным). Имена маршрутизаторов Traefik общие на
весь сервер. Во втором стеке переименуйте `hvatit-grpc` во всех метках (например, в `hvatit-staging-grpc`), привяжите
правило к его имени (раздел 4, шаг 3) и дайте приоритет выше:

```yaml
      - 'traefik.http.routers.hvatit-staging-grpc.rule=Host(`staging.example.org`) && PathPrefix(`/hvatit.v1.`)'
      - traefik.http.routers.hvatit-staging-grpc.priority=1100
      - traefik.http.routers.hvatit-staging-grpc.entrypoints=https
      - traefik.http.routers.hvatit-staging-grpc.tls=true
      - traefik.http.routers.hvatit-staging-grpc.service=hvatit-staging-grpc
      - traefik.http.services.hvatit-staging-grpc.loadbalancer.server.port=9090
      - traefik.http.services.hvatit-staging-grpc.loadbalancer.server.scheme=h2c
```

**Прокси Caddy вместо Traefik** (Servers → Proxy): метки Traefik на нём не действуют. Замените восемь строк
`traefik.*` двумя закомментированными строками `caddy_0.*` из файла стека. Таймаут из раздела 5 Caddy не нужен.

## 17. Безопасность

- **Все переменные стека видны всем его контейнерам.** Coolify 4.7 передаёт `.env` стека каждому контейнеру, так что
  ключ ИИ есть и у `postgres`, и у `photos-init`. Не добавляйте в этот стек чужие сервисы.
- **Запертые переменные** скрыты в панели и API, но на сервере лежат открытым текстом в
  `/data/coolify/services/<uuid>/.env`: доступ к серверу по SSH — это доступ ко всем ключам.
- **Код приглашения — это вход.** Он виден в терминале и в выводе задачи. Вывод задачи остаётся в базе Coolify и после
  её удаления, поэтому лучше терминал, коды — с `--ttl 1h`, и используйте их сразу (использованный код больше не
  действует); утёкший код отзовите в приложении («Люди» → «Отозвать»).
- **API Coolify** выключен по умолчанию — оставьте так или ограничьте **Allowed IPs**. Токен `root` — ключ от всего
  сервера: после скрипта удалите его (**Keys & Tokens → API Tokens** → Revoke).
- **Панель Coolify** (8000, 6001, 6002) не должна быть открыта миру (раздел 3); у администратора — двухфакторный вход.
- **Сохраните `/data/coolify/source/.env`** вне сервера: без `APP_KEY` резервная копия Coolify не расшифруется.
- **Удаление стека не удаляет его резервные копии**, если не отметить и их (раздел 18): дампы базы и архивы фото
  остаются в `/data/coolify/backups/` на сервере (и в S3). Если удаляете сервер «Хватит жрать» насовсем — удалите и
  их: там данные людей.
- Как сервер обращается с данными людей и что остаётся на операторе — [selfhost.md, раздел 10](selfhost.md#10-оператор-и-данные-людей).

## 18. Удаление стека

После пробного запуска, неудачного первого запуска или когда сервер закрывается насовсем:

1. Стек → **Danger Zone** → **Delete service**. В окне отметьте тома, подключённые сети, файлы конфигурации и очистку
   Docker; резервные копии — тоже, если они не нужны (сервер закрывается насовсем). Введите имя стека, подтвердите.
   Контейнеры, тома `hvatit-postgres` и `hvatit-photos` (база и фото) и `/data/coolify/services/<uuid>/` на сервере
   удаляются.
2. Проект, если он теперь пуст: **Projects** → проект → **Settings** → **Delete project**.

Через API (`auth` — как в разделе 15; `&delete_backups=true` удалит и резервные копии):

```bash
curl -sS -X DELETE -H @<(auth) \
  "$COOLIFY_URL/api/v1/services/<uuid>?delete_volumes=true&delete_configurations=true&docker_cleanup=true&delete_connected_networks=true"
curl -sS -X DELETE -H @<(auth) "$COOLIFY_URL/api/v1/projects/<project uuid>"
```
