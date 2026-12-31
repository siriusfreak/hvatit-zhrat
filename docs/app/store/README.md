# Материалы для App Store и Google Play

| Файл | Что | Куда |
|---|---|---|
| [listing-ru.md](listing-ru.md) | название, подзаголовок, рекламный текст, ключевые слова, описание, «Что нового» — по-русски | App Store Connect (русский), Play Console (ru-RU) |
| [listing-en.md](listing-en.md) | то же по-английски | вторая локализация |
| [app-privacy.md](app-privacy.md) | ответы «Конфиденциальность приложения» и сверка с `PrivacyInfo.xcprivacy` | App Store Connect |
| [data-safety.md](data-safety.md) | ответы «Безопасность данных» и связанные декларации | Play Console |
| [play-auto.md](play-auto.md) | сборка с автопоиском: декларация о фото, тексты, ответы, порядок и откат | Play Console |
| [review-notes.md](review-notes.md) | заметки для App Review и «Доступ к приложению» | App Store Connect, Play Console |
| [screenshots.md](screenshots.md) | какие экраны снимать, размеры, как снимать | обе карточки |
| `whatsnew/whatsnew-<язык>` | примечания к релизу Google Play (до 500 символов) | их загружает `release-android.yml` |
| `check.py` | проверка длины каждого поля | `python3 docs/app/store/check.py`; в CI — `store.yml` |

Политики конфиденциальности здесь нет: она одна — страница `https://hvatit.siriusfrk.me/privacy`, которую
сервер отдаёт из `internal/httpsite/templates/privacy.tmpl` (там же `/support` и `/delete-account`). Ответы о
данных в этой папке сверяются с ней; что она должна сказать до отправки — [../RELEASE.md](../RELEASE.md), § 3.6.

Поле текста — блок ```` ```text ```` под меткой `<!-- field: <имя> max=<лимит> -->`: скрипт находит все такие
блоки и сверяет длину с лимитом магазина. Квадратные скобки (`[КОНТАКТ: e-mail]`, `[ИМЯ ВЛАДЕЛЬЦА]`) —
то, что заполняет тот, кто выпускает приложение. Названия экранов и кнопок — из
[../DESIGN.md](../DESIGN.md). Порядок выпуска — [../RELEASE.md](../RELEASE.md).
