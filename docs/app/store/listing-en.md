# Store texts — English (second localization)

App Store Connect: add the localization «English (U.S.)» (or «English (U.K.)»); Play Console: «Manage translations →
en-US». The app speaks English on every device whose language is not Russian, and Settings «Язык / Language» switches it
(docs/app/ADR-0003-i18n.md). Same markers as in listing-ru.md; check with `python3 docs/app/store/check.py`.

The English name is «Stop Overeating» (ADR-0003); the Russian «Хватит жрать» stays the brand on the login screen
and in the Russian listing. A store name is unique per store: if «Stop Overeating» is taken, use
«Stop Overeating: Food Diary».

## App Store

### Name (30)
<!-- field: appstore.en.name max=30 single-line -->
```text
Stop Overeating
```

### Subtitle (30)
<!-- field: appstore.en.subtitle max=30 single-line -->
```text
Food diary from your photos
```

### Promotional text (170)
<!-- field: appstore.en.promotional_text max=170 -->
```text
Snap your lunch and the app does the rest: it finds the photo, counts calories and macros and drafts the entry. All you do is tap Log it.
```

### Keywords (100)
<!-- field: appstore.en.keywords max=100 single-line keywords -->
```text
calorie counter,food diary,meal photo,macros,diet,weight loss,nutrition,water,AI,health,weight
```

### Description (4000)
<!-- field: appstore.en.description max=4000 -->
```text
Stop Overeating is a food diary with a dry sense of humor.

You already take pictures of your food. Stop Overeating turns them into a food diary: no typing, no searching a product database, no guilt (well, almost).

HOW IT WORKS
• Take a picture of your plate as usual, with the iPhone camera.
• The app finds new food photos in your library by itself. Whether a photo shows food is decided on the iPhone: selfies, screenshots and cats never leave it.
• Photos of one meal are grouped (three photos of breakfast are one breakfast), and an AI drafts the entry: dishes, grams, calories, protein, fat, carbs and fiber.
• A notification tells you what it found: the dishes and their calories. You check the draft, correct it by text or voice if needed ("it was turkey, not chicken") and tap Log it. Or Log all, right from the notification.
• Hands-free: turn on auto-log, and confident drafts are saved by themselves after the number of hours you choose.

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
Sign in with an account of the Stop Overeating service. If you kept a diary in its Telegram bot («Хватит жрать»), get a code there and move all entries into the app.

Stop Overeating helps you keep a food diary and is not a medical device: calories and macros are an AI estimate from a photo, not a lab analysis.
```

### What's New — first version (4000)
<!-- field: appstore.en.whats_new max=4000 -->
```text
First version: a food diary from your photos, AI drafts you only have to log, Apple Health, and reminders that leave you alone once everything is logged.
```

## Google Play

### Title (30)
<!-- field: play.en.title max=30 single-line -->
```text
Stop Overeating
```

### Short description (80)
<!-- field: play.en.short_description max=80 single-line -->
```text
Snap your food: AI counts calories and macros, you just log it.
```

### Full description (4000)
<!-- field: play.en.full_description max=4000 -->
```text
Stop Overeating is a food diary with a dry sense of humor.

You already take pictures of your food. Stop Overeating turns them into a food diary: no typing, no searching a product database, no guilt (well, almost).

HOW IT WORKS
• Take a picture in the app, pick photos from your gallery (all of today's at once is fine) or share them from any app.
• The app sorts the photos into meals by the time they were taken (three photos of breakfast are one breakfast), and an AI drafts the entry: dishes, grams, calories, protein, fat, carbs and fiber.
• A notification tells you what it found: the dishes and their calories. You check the draft, correct it by text or voice if needed ("it was turkey, not chicken") and tap Log it. Or Log all, right from the notification.
• Hands-free: turn on auto-log, and confident drafts are saved by themselves after the number of hours you choose.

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
Sign in with an account of the Stop Overeating service. If you kept a diary in its Telegram bot («Хватит жрать»), get a code there and move all entries into the app.

Stop Overeating helps you keep a food diary and is not a medical device: calories and macros are an AI estimate from a photo, not a lab analysis.
```

Google Play release notes (500 characters) are in `whatsnew/whatsnew-en-US`.
