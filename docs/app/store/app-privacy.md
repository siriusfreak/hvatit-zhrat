# App Store: «Конфиденциальность приложения» (App Privacy) и манифест конфиденциальности

App Store Connect → приложение → «Конфиденциальность приложения» → «Начать». Ответы ниже должны совпадать с
политикой на `https://hvatit.siriusfrk.me/privacy` (`internal/httpsite/templates/privacy.tmpl`; сверка —
`docs/app/RELEASE.md`, § 3.6) и с `NSPrivacyCollectedDataTypes` в `app/mobile/ios/PrivacyInfo.xcprivacy`.
«Собираются» по определению Apple — уходят с телефона и хранятся дольше, чем нужно для ответа на запрос в
реальном времени. Данные, которые обрабатывает Anthropic по нашему поручению, считаются собранными нами:
отдельно их не заявляют.

## Общие ответы

| Вопрос | Ответ |
|---|---|
| Собираете ли вы данные? | Да |
| Используются ли данные для отслеживания (tracking)? | Нет — ни один тип |
| Связаны ли данные с личностью пользователя? | Да — все типы ниже (всё хранится в аккаунте) |
| Цели | Только «Функциональность приложения» (App Functionality) |
| Реклама, аналитика, персонализация рекламы, «Другие цели» | Нет |

## Типы данных

| Категория App Store | Тип | Что именно | Собирается | Связан | Tracking | Цель |
|---|---|---|---|---|---|---|
| Контактная информация | Имя | имя из аккаунта Keycloak | да | да | нет | функциональность |
| Контактная информация | Адрес электронной почты | e-mail из аккаунта | да | да | нет | функциональность |
| Здоровье и фитнес | Здоровье | приёмы пищи и нутриенты, вода, вес, профиль (рост, возраст, пол, цель) | да | да | нет | функциональность |
| Здоровье и фитнес | Фитнес | тренировки, шаги, активная энергия из Apple Health; активность из дневника | да | да | нет | функциональность |
| Пользовательский контент | Фото или видео | фото еды, чеков и весов (уменьшенные JPEG) | да | да | нет | функциональность |
| Пользовательский контент | Другой пользовательский контент | тексты о еде (и расшифровки голосовых), исправления черновиков | да | да | нет | функциональность |
| Покупки | История покупок | журнал покупок из чеков (магазин, позиции, цены) | да | да | нет | функциональность |
| Идентификаторы | Идентификатор пользователя | sub Keycloak, внутренний id, Telegram ID при привязке | да | да | нет | функциональность |
| Идентификаторы | Идентификатор устройства | случайный id установки; push-токен, когда появятся пуши | да | да | нет | функциональность |

Не собираются: местоположение (часовой пояс — не местоположение; фото уходят без метаданных, оба моста
пересохраняют JPEG), контакты, финансовая информация (платёжные данные), конфиденциальная информация,
история браузера и поиска, данные об использовании (аналитики в приложении нет), диагностика
(крэш-репортера нет), окружение, тело, **аудиоданные**: голосовую запись сервер расшифровывает в момент
запроса и не хранит (`internal/diary/submit.go`, `SubmitVoice` → `Transcribe`), остаётся текст — он в строке
«Другой пользовательский контент».

Если позже появится крэш-репортер или аналитика — добавить «Диагностика → Данные о сбоях / о
производительности», цель «Аналитика», и обновить политику.

## Манифест `PrivacyInfo.xcprivacy` (сверка с этой таблицей)

- `NSPrivacyTracking` = false, `NSPrivacyTrackingDomains` = [].
- `NSPrivacyCollectedDataTypes` — по словарю на каждую строку таблицы: `NSPrivacyCollectedDataTypeLinked`
  = true, `NSPrivacyCollectedDataTypeTracking` = false, `NSPrivacyCollectedDataTypePurposes` =
  [`NSPrivacyCollectedDataTypePurposeAppFunctionality`]. Типы:
  `NSPrivacyCollectedDataTypeName`, `NSPrivacyCollectedDataTypeEmailAddress`,
  `NSPrivacyCollectedDataTypeHealth`, `NSPrivacyCollectedDataTypeFitness`,
  `NSPrivacyCollectedDataTypePhotosorVideos`, `NSPrivacyCollectedDataTypeOtherUserContent`,
  `NSPrivacyCollectedDataTypePurchaseHistory`, `NSPrivacyCollectedDataTypeUserID`,
  `NSPrivacyCollectedDataTypeDeviceID`. В манифесте сейчас (26.12.2026) нет `PurchaseHistory` и есть лишний
  `AudioData`: лишний тип ничего не ломает, но манифест и ответы должны говорить одно.
- `NSPrivacyAccessedAPITypes` — API «с обязательной причиной», которые вызывает бинарник (код на Rust —
  это ваш код): `NSPrivacyAccessedAPICategoryFileTimestamp` → `C617.1`,
  `NSPrivacyAccessedAPICategorySystemBootTime` → `35F9.1`, `NSPrivacyAccessedAPICategoryUserDefaults` →
  `CA92.1`, `NSPrivacyAccessedAPICategoryDiskSpace` → `E174.1` (только если используется). Проверка на
  архиве, который собрал `app/mobile/release-ios.sh`:

  ```sh
  app=$(echo app/mobile/ios/build/release/*.xcarchive/Products/Applications/*.app)
  nm -u -j "$app/$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")" \
    | grep -E '^_(f?stat(at)?|lstat|f?getattrlist(at|bulk)?|mach_absolute_time|f?statv?fs(64)?)$|NSUserDefaults|systemUptime'
  ```

  Каждый найденный символ должен быть покрыт категорией в манифесте, иначе после загрузки придёт письмо
  ITMS-91053.

## Сторонние SDK

На iOS сторонних SDK нет: только системные фреймворки Apple и Rust-код в самом бинарнике. Манифесты
сторонних SDK и подписи SDK (ITMS-91061) не требуются.
