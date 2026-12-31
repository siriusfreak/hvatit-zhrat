# Google Play: сборка с автопоиском (flavor `auto`)

Всё, что меняется в Play Console, когда вместо `play` выходит `auto` (ADR A13). До отправки действуют тексты
`listing-*.md` и ответы `data-safety.md` для `play`; если Google откажет, к ним и возвращаемся (внизу).
Длины полей проверяет `check.py`.

**Правило Google** ([доступ к фото и видео](https://support.google.com/googleplay/android-developer/answer/14115180)):
`READ_MEDIA_IMAGES` можно просить, только если широкий доступ нужен основной функции, а системного выбора фото для неё
мало. Нужна декларация в Play Console; тем, кто широкий доступ не дал, приложение должно оставить другой путь.
Анкета появляется, когда загружена сборка с этим разрешением: одно поле на 250 знаков, видео не просит.

## 1. Декларация «Разрешения на доступ к фото и видео»

`READ_MEDIA_IMAGES` — нужно; `READ_MEDIA_VIDEO` — не запрашивается; доступ — постоянный, не разовый.

### Единственное поле анкеты (250), как она выглядит с 2026-12-31
<!-- field: play_auto.declaration_field max=250 single-line -->
```text
Automatic food diary: it finds meals in new camera photos by itself, also in the background, with on-device recognition. Pickers return only photos chosen by hand while the app is open, so new meals are missed. Without access, the picker still works.
```

### Основная функция и зачем ей доступ (коротко, для переписки с проверяющими)
<!-- field: play_auto.declaration_short max=500 -->
```text
The app is an automatic food diary: people photograph meals with their usual camera and the app finds those photos by itself. It scans new camera pictures in the background, decides on the device which show food, and turns them into diary drafts. This is its core feature and needs persistent read access to images. The Photo Picker cannot do it: it returns only photos picked by hand while the app is open, so new meals would never be found. Without access, picker, camera and Share still work.
```

### Подробно
<!-- field: play_auto.declaration_long max=4000 -->
```text
CORE FUNCTIONALITY
«Хватит жрать» (Stop Overeating) is a food diary that keeps itself. The person takes pictures of meals with the phone's own camera and does nothing else. The app notices new pictures, recognises on the device which of them show food, groups the photos of one meal and prepares a diary entry that the person confirms. The store description and the first-run screen present this as the main feature.

WHY BROAD, PERSISTENT ACCESS IS NEEDED
Meals are photographed several times a day, at any time, usually without opening our app. To find these photos the app has to read images added to the camera folders since the last check, including while it is in the background. It cannot know in advance which images they will be.

WHY THE PHOTO PICKER IS NOT SUFFICIENT
The Photo Picker needs the app in the foreground and a person choosing each photo. It gives no access to photos taken later and cannot run in the background. With it, the person would have to remember every meal and select its photos by hand, which is exactly the work this app removes. "Selected photos" access has the same limit: photos taken afterwards are not included.

WHAT IS ACCESSED
- Only images, never videos (READ_MEDIA_VIDEO is not requested).
- Only camera folders (DCIM, Pictures/Camera). Screenshots and pictures saved by other apps are skipped.
- Only photos taken since the day the person turned the feature on; older photos are left alone.

WHAT LEAVES THE DEVICE
Classification runs on the device (ML Kit image labeling with a bundled model). Photos not recognised as food are not uploaded. Photos recognised as food are scaled down and sent over TLS to our server, where an AI (Claude by Anthropic, as our service provider) drafts the entry. This happens only after separate, explicit consent to AI processing. Photos are not used for advertising and are not sold.

CONTROL
Before the system dialog, a screen in the app says that new photos are searched even while the app is closed, that food photos are sent to the server and read by an AI, and that access to all photos is needed. Access is requested only after a tap on the button. The feature can be turned off in Settings at any time. The app never changes or deletes gallery photos by itself: an optional clean-up of already logged photos is off by default and goes through Android's own confirmation dialog. People can delete the account with all photos and data in the app.

WITHOUT THE PERMISSION
The app stays fully usable: the in-app camera, the system Photo Picker and Share all work without it.
```

### Видео, если анкета его попросит (до 30–60 с, экран телефона)
1. Вход, согласие на ИИ, экран «Еду в галерее найду сам» с раскрытием, нажатие «Разрешить доступ к фото», системное
   окно, выбор доступа ко всем фото.
2. Выйти из приложения, снять тарелку обычной камерой.
3. Уведомление «Нашлось на фото», черновик, «Записать».
4. «Настройки» → «Искать еду в галерее» выключается.

## 2. Страница в магазине

Название и краткое описание (ru, en) — новые краткие, чтобы автопоиск был виден сразу.

### Краткое описание, ru-RU (80)
<!-- field: play_auto.short_description max=80 single-line -->
```text
Сам находит фото еды в галерее и считает калории. Вы просто записываете.
```

### Краткое описание, en-US (80)
<!-- field: play_auto.en.short_description max=80 single-line -->
```text
Finds food photos in your gallery and counts calories. You just log them.
```

### Полное описание, ru-RU (4000)
<!-- field: play_auto.full_description max=4000 -->
```text
Вы и так фотографируете еду. «Хватит жрать» превращает эти снимки в дневник питания — без ручного ввода, поиска продуктов в базе и угрызений совести (ну, почти без них).

КАК ЭТО РАБОТАЕТ
• Фотографируете тарелку как обычно — камерой телефона. Открывать приложение не нужно.
• Приложение само находит новые фото еды в галерее, даже когда оно закрыто. Это его главная функция. Есть ли на снимке еда, решает сам телефон: фото, на которых он её не увидел, никуда не отправляются.
• Снимки одного приёма пищи собираются вместе (три фото завтрака — это один завтрак), и ИИ составляет черновик: блюда, граммы, калории, белки, жиры, углеводы и клетчатка.
• Приходит уведомление «Нашлось на фото» — какие блюда и сколько в них калорий. Проверяете и, если нужно, поправляете: подсказки-кнопки и ручная правка граммов, калорий и названий применяются мгновенно, а остальное — текстом или голосом («это была индейка, а не курица»). Затем «Записать». Или «Записать все» прямо из уведомления.
• Совсем без рук: включите автозапись, и уверенные черновики сохранятся сами через заданное число часов.

ЕЩЁ УМЕЕТ
• Записать еду текстом или голосом: «гречка с котлетой и компот».
• Разобрать чек из магазина в журнал покупок, чтобы потом понимать, какой именно хлеб был в бутерброде. В калории чек не идёт.
• Вести воду в один тап из своих ёмкостей: сфотографируйте любимую бутылку или стакан один раз — приложение запомнит объём и узнает их на фото.
• Вести активность и «банк» калорий: перебор сегодня можно отработать прогулкой или разложить на несколько дней.
• Рассчитать норму калорий и БЖУ по росту, весу, возрасту и цели, показать прогресс за неделю и месяц.
• Напоминать о еде, воде и утреннем взвешивании, присылать итог дня и сообщать, что черновики ждут, — и молчать, если вы уже всё записали.

HEALTH CONNECT
С вашего разрешения приложение записывает приёмы пищи (калории, белки, жиры, углеводы, клетчатку) и воду в Health Connect, а оттуда берёт вес, тренировки, шаги и активные калории — в том числе в фоне, чтобы нормы дня были верными с утра. Тренировки уменьшают долг по калориям, новый вес пересчитывает норму.

ПРИВАТНОСТЬ
• Фото и тексты уходят на распознавание ИИ (Claude от Anthropic) только после вашего явного согласия.
• Для автопоиска нужен доступ ко всем фото. Приложение просматривает новые снимки на самом телефоне и отправляет на сервер только те, на которых распознало еду. Старые фото оно не трогает.
• Без этого доступа тоже можно: снимайте в приложении, выбирайте фото сами или присылайте через «Поделиться». Автопоиск выключается в настройках.
• Данные хранятся на нашем сервере в Германии. Ни рекламы, ни трекинга. Аккаунт и все данные удаляются прямо в приложении.

ДОСТУП
Вход — через аккаунт сервиса «Хватит жрать». Интерфейс — на русском и английском. Если вы вели дневник в Telegram-боте «Хватит жрать», возьмите в нём код и перенесите все записи в приложение.

«Хватит жрать» помогает вести дневник питания и не является медицинским изделием: калории и БЖУ — оценка ИИ по фото, а не лабораторный анализ.
```

### Полное описание, en-US (4000)
<!-- field: play_auto.en.full_description max=4000 -->
```text
Stop Overeating is a food diary with a dry sense of humor.

You already take pictures of your food. Stop Overeating turns them into a food diary: no typing, no searching a product database, no guilt (well, almost).

HOW IT WORKS
• Take a picture of your plate as usual, with your phone's camera. No need to open the app.
• The app finds new food photos in your gallery by itself, even while it is closed. This is its main feature. Whether a photo shows food is decided on the phone: photos where it sees none are not sent anywhere.
• Photos of one meal are grouped (three photos of breakfast are one breakfast), and an AI drafts the entry: dishes, grams, calories, protein, fat, carbs and fiber.
• A notification tells you what it found: the dishes and their calories. You check the draft and correct it if needed: suggestion buttons and manual edits of grams, calories and names apply instantly, the rest goes by text or voice ("it was turkey, not chicken"). Then tap Log. Or Log all, right from the notification.
• Hands-free: turn on auto-log, and confident drafts are saved by themselves after the number of hours you choose.

ALSO
• Log food by text or voice: "buckwheat with a cutlet and a glass of kompot".
• Read a store receipt into a purchase log, so the app later knows which bread was in that sandwich. Receipts never count as calories.
• Track water in one tap from your own containers: photograph your favorite bottle or glass once, and the app remembers its volume and recognizes it in photos.
• Track activity and a calorie "bank": go over today and walk it off, or spread it over a few days.
• Work out your calorie and macro targets from height, weight, age and goal; show progress by week and month.
• Remind you about meals, water and the morning weigh-in, send a daily summary and tell you that drafts are waiting — and stay quiet when you have already logged everything.

HEALTH CONNECT
With your permission the app writes meals (calories, protein, fat, carbohydrates, fiber) and water to Health Connect and reads your weight, workouts, steps and active calories from it, also in the background, so that the day's targets are right from the morning. Workouts reduce your calorie debt; a new weight updates your targets.

PRIVACY
• Photos and texts are sent to an AI (Claude by Anthropic) for recognition only after you explicitly agree.
• Auto-find needs access to all photos. The app looks at new shots on the phone itself and sends to the server only those in which it recognised food. It leaves older photos alone.
• It works without this access too: take photos in the app, pick them yourself or send them with Share. Auto-find can be turned off in Settings.
• Data is stored on our server in Germany. No ads, no tracking. You can delete your account and all data in the app.

ACCESS
Sign in with an account of the Stop Overeating service. The interface is in Russian and English. If you kept a diary in its Telegram bot («Хватит жрать»), get a code there and move all entries into the app.

Stop Overeating helps you keep a food diary and is not a medical device: calories and macros are an AI estimate from a photo, not a lab analysis.
```

## 3. Что нового (500)

<!-- field: play_auto.whatsnew_ru max=500 -->
```text
Приложение теперь само находит фото еды в галерее. Снимайте тарелку обычной камерой, а черновик появится в «Нашлось», даже если приложение закрыто.
Если вы уже пользуетесь приложением, включите: «Настройки» → «Искать еду в галерее» и разрешите доступ ко всем фото.
Еду телефон распознаёт сам: на сервер уходят только фото, на которых он её увидел.
```

<!-- field: play_auto.whatsnew_en max=500 -->
```text
The app now finds food photos in your gallery by itself. Shoot your plate with the usual camera and a draft appears in Found, even if the app is closed.
Already using the app? Turn it on: Settings → Find food in the gallery, and allow access to all photos.
Your phone recognises the food: only photos where it sees food go to the server.
```

## 4. «Безопасность данных»: что изменить против `play`

| Строка | Было (`play`) | Стало (`auto`) |
|---|---|---|
| Фото | собирается, по желанию, функциональность | то же: автопоиск можно не включать |
| Идентификаторы устройства или другие | функциональность | функциональность **и аналитика** (id установки ML Kit) |
| Диагностика | не заявлена | собирается, не передаётся, обязательно, **аналитика** (ML Kit: модель, версии, задержки, коды ошибок) |

Почему — `data-safety.md`, сноска (2).

## 5. «Доступ к приложению»: инструкция проверяющему (500)

<!-- field: play_auto.review_instructions max=500 -->
```text
Keep the preset server (hvatit.siriusfrk.me). Tap «Sign in», use this username and password (not Google or Yandex); the account is pre-approved. Accept the AI consent. On «I'll find food in your gallery» tap «Allow photo access», allow all. Leave the app, photograph any food, wait 20 min (photos of one meal are grouped), reopen: a draft is in «Found», tap «Log». Faster, without the permission: «+» → «From your gallery», pick a food photo. Auto-search can be turned off in Settings.
```

## 6. Порядок

1. Политика на сервере уже говорит о фоновом поиске и ML Kit (раздел 2 `privacy.tmpl`): сначала сервер, потом анкеты.
2. Загрузить AAB `auto` в закрытый тест, сохранить черновиком: в «Содержании приложения» появится анкета о фото.
3. Заполнить её (§ 1), «Безопасность данных» (§ 4), «Доступ к приложению» (§ 5), страницу в магазине (§ 2).
4. Отправить всё одной проверкой.

**Отказ:** убрать `auto` из выпуска, вернуть тексты `listing-*.md` и ответы для `play`, выпустить `play` со следующим
номером сборки. У кого автопоиск уже работал, он выключится сам: сборка `play` галерею не читает.
