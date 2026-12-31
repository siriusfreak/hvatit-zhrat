# Заметки для проверки (App Review, Google Play «Доступ к приложению»)

Проверяющие Apple и Google читают по-английски и сидят в США: сервер сборки (у официальной —
`hvatit.siriusfrk.me`) и страница его сервиса входа должны отвечать оттуда все дни проверки. Тексты ниже
написаны для официальной сборки (вход через Keycloak с кнопками Google и Яндекса); форк правит их под свой сервер.

## Что подготовить один раз

1. **Демо-аккаунт** в сервисе входа сервера (`HZ_AUTH=oidc`): пользователь с паролем, без сторонних аккаунтов,
   например `hvatit-review`, с ролью `OIDC_APPROVE_ROLE` (по умолчанию `hvatit`) — тогда бэкенд сразу даёт
   доступ, без одобрения (ADR-0001 A6). Имя и пароль — в менеджере секретов, рядом с ключами релиза. У сервера
   с приглашениями (`HZ_AUTH=local`) вместо пароля — код из `foodbot invite`: он одноразовый, на каждую
   проверку нужен новый. Аккаунт не удалять, пока идут проверки; после каждой проверки можно очистить его
   дневник.
2. **Образцы фото**: 3–4 снимка еды (тарелка, бутерброд, суп) и фото чека — во вложение App Review
   («Вложение» на странице версии) и в Google Drive с публичной ссылкой для Google. Проверяющий сохранит их
   в «Фото» и выберет в приложении.
3. Названия экранов и кнопок ниже — из `docs/app/DESIGN.md` (S01–S34, уведомления — § 11); перед отправкой
   сверить их с собранной версией.

## App Store Connect → версия → «Информация для проверки приложения»

- «Требуется вход»: да; имя пользователя и пароль — демо-аккаунта (п. 1).
- Контакт: [ИМЯ ВЛАДЕЛЬЦА], [ТЕЛЕФОН], [КОНТАКТ: e-mail].
- Вложение: образцы фото (п. 2).
- Заметки (до 4000 символов):

<!-- field: review.appstore_notes max=4000 -->
```text
«Хватит жрать» (Stop Overeating) is a food diary in Russian and English (it follows the device language; Settings → «Язык / Language» switches it). Meal photos become diary drafts that an AI (Claude by Anthropic) fills in on our server; the person confirms each draft.

SIGN-IN
Tap «Войти». Our sign-in page (Keycloak, our own server) opens in an in-app browser session. Use the username and password above; please do not use the Google or Yandex buttons. The demo account is approved in advance, so you get straight into the app.

WHAT TO TRY (about 3 minutes)
Settings («Настройки») open from the avatar at the top of the «Сегодня» screen.
1. AI consent (Guideline 5.1.2(i)): right after sign-in the screen «Еду распознаёт ИИ» explains that meal photos and texts are sent to Anthropic Claude for recognition. Tap «Согласен». Without consent the server accepts no photos and nothing is recognised.
2. A photo: tap «+» in the middle of the tab bar, then «Из галереи», and pick one of the attached sample photos (save them to Photos first), or «Сфотографировать» any food. Within about a minute a draft with dishes, grams and calories appears in the «Нашлось» tab; open it and tap «Записать».
3. Automatic mode: allow full photo library access when the app asks («Разрешить доступ к фото»; later: Settings → «Искать еду в галерее»). New food photos are then found automatically; whether a photo shows food is decided on the device with the Vision framework, and other photos never leave it. A notification «Нашлось на фото» names the dishes and calories. Full library access is the core of this feature; with limited or no access the app keeps working with the camera and the photo picker.
4. Apple Health: «Подключить Здоровье» during onboarding, or Settings → «Здоровье». The app writes meals (dietary energy, protein, fat, carbohydrates, fiber) and water, and reads body mass, workouts, steps and active energy. HealthKit data is not used for advertising and is not stored in iCloud; the HealthKit records themselves are never sent to the AI (it only sees the day's calorie targets, which workouts can change).
5. Reminders: Settings → «Напоминания» (local notifications; a meal reminder is skipped when that meal is already logged).
6. Account deletion (Guideline 5.1.1(v)): Settings → «Удалить аккаунт и данные», then hold the button for two seconds (with VoiceOver, a double tap opens a confirmation dialog instead). This deletes the app account and all of its data right away. For people who no longer have the app, https://hvatit.siriusfrk.me/delete-account explains how to request deletion by e-mail; such requests are completed within 30 days.

BACKGROUND MODES
Background fetch and background processing are used to find new food photos, upload them and sync Apple Health while the app is not open.

ENCRYPTION
The app uses standard TLS (rustls) for its connection to our server and no other encryption.

The server runs 24/7 at https://hvatit.siriusfrk.me. Questions: [КОНТАКТ: e-mail].
```

## Google Play → «Содержание приложения» → «Доступ к приложению»

«Часть функций или все функции ограничены» → «Добавить инструкции»: название «Demo account», имя
пользователя и пароль демо-аккаунта (п. 1), и текст:

<!-- field: review.play_instructions max=500 -->
```text
Tap «Войти» and sign in on our page with this username and password (not with Google or Yandex). The account is approved in advance. Accept the AI consent («Согласен»), then tap «+» → «Из галереи» and pick any food photo: a draft with calories appears in the «Нашлось» tab in about a minute; tap «Записать». Sample photos: [ССЫЛКА НА ОБРАЗЦЫ ФОТО].
```
