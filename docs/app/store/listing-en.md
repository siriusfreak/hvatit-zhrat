# Store texts — English (second localization)

App Store Connect: add the localization «English (U.S.)» (or «English (U.K.)»); Play Console: «Manage translations →
en-US». The app itself speaks Russian: say so in the first line, people outside Russian-speaking families should
not be surprised. Same markers as in listing-ru.md; check with `python3 docs/app/store/check.py`.

The name stays «Хватит жрать» in every language (a store name is unique per store, so one name is simpler to
keep). If a store wants a Latin one for this page: «Hvatit Zhrat: Food Diary».

## App Store

### Name (30)
<!-- field: appstore.en.name max=30 single-line -->
```text
Хватит жрать
```

### Subtitle (30)
<!-- field: appstore.en.subtitle max=30 single-line -->
```text
Food diary from your photos
```

### Promotional text (170)
<!-- field: appstore.en.promotional_text max=170 -->
```text
Snap your lunch and the app does the rest: it finds the photo, counts calories and macros and drafts the entry. All you do is tap Confirm.
```

### Keywords (100)
<!-- field: appstore.en.keywords max=100 single-line keywords -->
```text
calorie counter,food diary,meal photo,macros,diet,weight loss,nutrition,water,AI,health,russian
```

### Description (4000)
<!-- field: appstore.en.description max=4000 -->
```text
The app is in Russian. «Хватит жрать» means "stop stuffing yourself", and that is the tone.

You already take pictures of your food. «Хватит жрать» turns them into a food diary: no typing, no searching a product database, no guilt (well, almost).

HOW IT WORKS
• Take a picture of your plate as usual, with the iPhone camera.
• The app finds new food photos in your library by itself. Whether a photo shows food is decided on the iPhone: selfies, screenshots and cats never leave it.
• Photos of one meal are grouped (three photos of breakfast are one breakfast), and an AI drafts the entry: dishes, grams, calories, protein, fat, carbs and fiber.
• A notification tells you what it found: the dishes and their calories. You check the draft, correct it by text or voice if needed ("it was turkey, not chicken") and tap Confirm. Or Confirm all, right from the notification.
• Hands-free: turn on auto-confirm, and confident drafts are saved by themselves after the number of hours you choose.

ALSO
• Log food by text or voice: "buckwheat with a cutlet and a glass of kompot".
• Read a store receipt into a purchase log, so the app later knows which bread was in that sandwich. Receipts never count as calories.
• Track water, activity and a calorie "bank": go over today and walk it off, or spread it over a few days.
• Work out your calorie and macro targets from height, weight, age and goal; show progress by week and month.
• Remind you about meals, water and the morning weigh-in, send a daily summary and tell you that drafts are waiting — and stay quiet when you have already logged everything.

APPLE HEALTH
With your permission the app writes meals (energy, protein, fat, carbohydrates, fiber) and water to Apple Health and reads your weight, workouts, steps and active energy from it. Workouts reduce your calorie debt; a new weight updates your targets.

PRIVACY
• Photos and texts are sent to an AI (Claude by Anthropic) for recognition only after you explicitly agree.
• Photos that the iPhone does not consider food, a receipt or a scale stay on the phone.
• Data is stored on our server in Germany. No ads, no tracking. You can delete your account and all data in the app.

ACCESS
Sign in with an account of the «Хватит жрать» service. If you kept a diary in the «Хватит жрать» Telegram bot, get a code there and move all entries into the app.

«Хватит жрать» helps you keep a food diary and is not a medical device: calories and macros are an AI estimate from a photo, not a lab analysis.
```

### What's New — first version (4000)
<!-- field: appstore.en.whats_new max=4000 -->
```text
First version: a food diary from your photos, AI drafts you only have to confirm, Apple Health, and reminders that leave you alone once everything is logged.
```

## Google Play

### Title (30)
<!-- field: play.en.title max=30 single-line -->
```text
Хватит жрать
```

### Short description (80)
<!-- field: play.en.short_description max=80 single-line -->
```text
Snap your food: AI counts calories and macros, you just confirm. In Russian.
```

### Full description (4000)
<!-- field: play.en.full_description max=4000 -->
```text
The app is in Russian. «Хватит жрать» means "stop stuffing yourself", and that is the tone.

You already take pictures of your food. «Хватит жрать» turns them into a food diary: no typing, no searching a product database, no guilt (well, almost).

HOW IT WORKS
• Take a picture in the app, pick photos from your gallery (all of today's at once is fine) or share them from any app.
• The app sorts the photos into meals by the time they were taken (three photos of breakfast are one breakfast), and an AI drafts the entry: dishes, grams, calories, protein, fat, carbs and fiber.
• A notification tells you what it found: the dishes and their calories. You check the draft, correct it by text or voice if needed ("it was turkey, not chicken") and tap Confirm. Or Confirm all, right from the notification.
• Hands-free: turn on auto-confirm, and confident drafts are saved by themselves after the number of hours you choose.

ALSO
• Log food by text or voice: "buckwheat with a cutlet and a glass of kompot".
• Read a store receipt into a purchase log, so the app later knows which bread was in that sandwich. Receipts never count as calories.
• Track water, activity and a calorie "bank": go over today and walk it off, or spread it over a few days.
• Work out your calorie and macro targets from height, weight, age and goal; show progress by week and month.
• Remind you about meals, water and the morning weigh-in, send a daily summary and tell you that drafts are waiting — and stay quiet when you have already logged everything.

HEALTH CONNECT
With your permission the app writes meals (calories, protein, fat, carbohydrates, fiber) and water to Health Connect and reads your weight, workouts, steps and active calories from it. Workouts reduce your calorie debt; a new weight updates your targets.

PRIVACY
• Photos and texts are sent to an AI (Claude by Anthropic) for recognition only after you explicitly agree.
• The app sees only the photos you pick yourself.
• Data is stored on our server in Germany. No ads, no tracking. You can delete your account and all data in the app.

ACCESS
Sign in with an account of the «Хватит жрать» service. If you kept a diary in the «Хватит жрать» Telegram bot, get a code there and move all entries into the app.

«Хватит жрать» helps you keep a food diary and is not a medical device: calories and macros are an AI estimate from a photo, not a lab analysis.
```

Google Play release notes (500 characters) are in `whatsnew/whatsnew-en-US`.
