//! Routes (DESIGN.md §2, §10): every screen S01–S41 by its place in the navigation, the four tabs, the
//! sheets, and [`ScreenId`]: the S-numbers of the spec with their slugs (the desktop gallery's file names).

use jiff::civil::Date;

/// The tab bar: four tabs around the «+» key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Today,
    Inbox,
    Charts,
    Bank,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Today, Tab::Inbox, Tab::Charts, Tab::Bank];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Today => t!("Сегодня", "Today"),
            Tab::Inbox => t!("Нашлось", "Found"),
            Tab::Charts => t!("Графики", "Charts"),
            Tab::Bank => t!("Банк", "Bank"),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Tab::Today => "today",
            Tab::Inbox => "inbox",
            Tab::Charts => "charts",
            Tab::Bank => "bank",
        }
    }

    pub fn root(self) -> Route {
        match self {
            Tab::Today => Route::Today,
            Tab::Inbox => Route::Inbox,
            Tab::Charts => Route::Charts,
            Tab::Bank => Route::Bank,
        }
    }
}

/// The targets wizard (S10–S12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetsStep {
    /// S10 «Посчитаем норму».
    About,
    /// S11 «Сколько двигаешься?».
    Activity,
    /// S12 «Твоя норма».
    Result,
}

/// The system notifications S37–S39 (drawn by the OS; the app shows previews of its own texts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemPreview {
    IosLock,
    IosExpanded,
    AndroidShade,
}

/// A full screen: a tab root, a pushed screen or a gate.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    /// S40: the launch screen while the session is restored.
    Splash,
    /// S01.
    Login,
    /// S02.
    AccessPending,
    /// S02b.
    AccessBlocked,
    /// S03.
    Consent,
    /// S04 (also Settings → Telegram, and `…/link?code=`).
    Telegram { code: Option<String> },
    /// S05 (iOS and the Android `auto` flavor).
    PhotosAuto,
    /// S06: limited (or denied) photo access.
    PhotosLimited { denied: bool },
    /// S07: the Android `play` flavor.
    PhotosShare,
    /// S08.
    Health,
    /// S09.
    NotificationsPrimer,
    /// S10–S12.
    Targets(TargetsStep),
    /// S13 (S14 and S15 are its states).
    Inbox,
    /// S16.
    Draft { id: i64 },
    /// S17 (S18 is its morning state).
    Today,
    /// S21.
    Meal { id: i64 },
    /// S23.
    History,
    /// S24.
    Day { date: Date },
    /// S25 (S26 is a scroll position of the same screen).
    Charts,
    /// S27.
    Bank,
    /// S29.
    Receipts,
    /// S30.
    Receipt { id: i64 },
    /// S31.
    Water,
    /// S41 «Что приготовить» (from S17: «Что приготовить на 905 ккал? ›»).
    Recipe,
    /// S43 «Ёмкости» (ADR-0005): the person's water containers, from S32 and from S31's header.
    Containers,
    /// S32.
    Settings,
    /// S33.
    Reminders,
    /// S34.
    DeleteAccount,
    /// S35.
    AdminUsers,
    /// S36.
    AdminAnnounce,
    /// S47 «Отзывы» (ADR-0006): the people's reports, from S35.
    AdminFeedback,
    /// S47b: one report.
    AdminReport { id: i64 },
    /// S48: the first-run tour, over everything (no tab bar).
    Tour,
    /// Settings → Здоровье: what goes to Health and what comes from it.
    HealthSettings,
    /// S37–S39.
    System(SystemPreview),
}

impl Route {
    /// The root screens of the tabs carry the tab bar; everything else is pushed over it.
    pub fn tab(&self) -> Option<Tab> {
        match self {
            Route::Today => Some(Tab::Today),
            Route::Inbox => Some(Tab::Inbox),
            Route::Charts => Some(Tab::Charts),
            Route::Bank => Some(Tab::Bank),
            _ => None,
        }
    }

    /// Screens that draw under the status bar themselves (the login art, the meal's photo header, the splash).
    pub fn full_bleed(&self) -> bool {
        matches!(
            self,
            Route::Login
                | Route::Meal { .. }
                | Route::Water
                | Route::Splash
                | Route::System(_)
                | Route::Tour
        )
    }

    /// The title of the screen (top bar, the stubs, the gallery).
    pub fn title(&self) -> &'static str {
        match self {
            Route::Splash => t!("Заставка", "Splash"),
            Route::Login => t!("Вход", "Sign in"),
            Route::AccessPending => t!("Ждём, пока откроют доступ", "Waiting for access"),
            Route::AccessBlocked => t!("Доступ закрыт", "Access revoked"),
            Route::Consent => t!("Еду распознаёт ИИ", "AI recognizes your food"),
            Route::Telegram { .. } => t!("Переезд из Telegram", "Moving from Telegram"),
            Route::PhotosAuto => t!("Еду в галерее найду сам", "I'll find food in your gallery"),
            Route::PhotosLimited { denied: false } => t!(
                "Видно только выбранные фото",
                "Only selected photos are visible"
            ),
            Route::PhotosLimited { denied: true } => {
                t!("Доступа к фото нет", "No access to photos")
            }
            Route::PhotosShare => t!("Фото — через «Поделиться»", "Photos via Share"),
            Route::Health => t!("Подружимся со Здоровьем", "Let's connect Health"),
            Route::NotificationsPrimer => t!("Напомню без занудства", "Reminders, not nagging"),
            Route::Targets(TargetsStep::About) => t!("Посчитаем норму", "Let's find your target"),
            Route::Targets(TargetsStep::Activity) => {
                t!("Сколько двигаешься?", "How active are you?")
            }
            Route::Targets(TargetsStep::Result) => t!("Твоя норма", "Your target"),
            Route::Inbox => t!("Нашлось", "Found"),
            Route::Draft { .. } => t!("Черновик", "Draft"),
            Route::Today => t!("Сегодня", "Today"),
            Route::Meal { .. } => t!("Приём пищи", "Meal"),
            Route::History => t!("История", "History"),
            Route::Day { .. } => t!("День", "Day"),
            Route::Charts => t!("Графики", "Charts"),
            Route::Bank => t!("Банк", "Bank"),
            Route::Receipts => t!("Чеки и покупки", "Receipts and groceries"),
            Route::Receipt { .. } => t!("Чек", "Receipt"),
            Route::Water => t!("Вода", "Water"),
            Route::Recipe => t!("Что приготовить", "What to cook"),
            Route::Containers => t!("Ёмкости", "Containers"),
            Route::Settings => t!("Настройки", "Settings"),
            Route::Reminders => t!("Напоминания", "Reminders"),
            Route::DeleteAccount => t!("Удалить аккаунт?", "Delete account?"),
            Route::AdminUsers => t!("Люди", "People"),
            Route::AdminAnnounce => t!("Объявление", "Announcement"),
            Route::AdminFeedback => t!("Отзывы", "Reports"),
            Route::AdminReport { .. } => t!("Отзыв", "Report"),
            Route::Tour => t!("Как тут всё устроено", "How it works"),
            Route::HealthSettings => t!("Здоровье", "Health"),
            Route::System(SystemPreview::IosLock) => t!("Экран блокировки", "Lock screen"),
            Route::System(SystemPreview::IosExpanded) => t!("Уведомление", "Notification"),
            Route::System(SystemPreview::AndroidShade) => t!("Шторка", "Notification shade"),
        }
    }

    /// The name of this screen in the «‹ …» of a screen pushed over it: the tab's label for a tab root, a short
    /// form of a long title, else the title.
    pub fn short_title(&self) -> &'static str {
        match self {
            Route::Receipts => t!("Чеки", "Receipts"),
            r => r.tab().map(Tab::label).unwrap_or_else(|| r.title()),
        }
    }

    /// The usual «‹ <parent>» label of a pushed screen ([`super::nav::Nav::back_label`] names the real one).
    pub fn back_label(&self) -> &'static str {
        match self {
            Route::Draft { .. } => t!("Нашлось", "Found"),
            Route::Meal { .. }
            | Route::History
            | Route::Water
            | Route::Settings
            | Route::Recipe => {
                t!("Сегодня", "Today")
            }
            Route::Day { .. } => t!("История", "History"),
            Route::Receipts => t!("Настройки", "Settings"),
            Route::Receipt { .. } => t!("Чеки", "Receipts"),
            Route::Reminders
            | Route::DeleteAccount
            | Route::AdminUsers
            | Route::HealthSettings
            | Route::Containers => {
                t!("Настройки", "Settings")
            }
            Route::AdminAnnounce | Route::AdminFeedback => t!("Люди", "People"),
            Route::AdminReport { .. } => t!("Отзывы", "Reports"),
            _ => t!("Назад", "Back"),
        }
    }
}

impl Route {
    /// The route as a path without ids (`/inbox/draft/:id`): what a report says the person was looking at.
    pub fn path(&self) -> &'static str {
        match self {
            Route::Splash => "/splash",
            Route::Login => "/login",
            Route::AccessPending => "/access",
            Route::AccessBlocked => "/access/blocked",
            Route::Consent => "/consent",
            Route::Telegram { .. } => "/telegram",
            Route::PhotosAuto => "/onboarding/photos",
            Route::PhotosLimited { .. } => "/onboarding/photos/limited",
            Route::PhotosShare => "/onboarding/photos/share",
            Route::Health => "/onboarding/health",
            Route::NotificationsPrimer => "/onboarding/notifications",
            Route::Targets(TargetsStep::About) => "/onboarding/targets",
            Route::Targets(TargetsStep::Activity) => "/onboarding/targets/activity",
            Route::Targets(TargetsStep::Result) => "/onboarding/targets/result",
            Route::Inbox => "/inbox",
            Route::Draft { .. } => "/inbox/draft/:id",
            Route::Today => "/today",
            Route::Meal { .. } => "/meal/:id",
            Route::History => "/history",
            Route::Day { .. } => "/history/:date",
            Route::Charts => "/charts",
            Route::Bank => "/bank",
            Route::Receipts => "/receipts",
            Route::Receipt { .. } => "/receipts/:id",
            Route::Water => "/water",
            Route::Recipe => "/recipe",
            Route::Containers => "/containers",
            Route::Settings => "/settings",
            Route::Reminders => "/settings/reminders",
            Route::DeleteAccount => "/settings/delete",
            Route::AdminUsers => "/admin/users",
            Route::AdminAnnounce => "/admin/announce",
            Route::AdminFeedback => "/admin/feedback",
            Route::AdminReport { .. } => "/admin/feedback/:id",
            Route::Tour => "/tour",
            Route::HealthSettings => "/settings/health",
            Route::System(_) => "/system",
        }
    }
}

/// A sheet over the current screen (§2): the scrim and the screen stay under it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Sheet {
    /// S19 «Что добавим?».
    Add,
    /// S19's text sheet «Напиши, что съел».
    Text,
    /// S20 «Наговори, что съел».
    Voice,
    /// S22: the grams of an item of a meal or a draft.
    Grams { meal: i64, item: usize },
    /// S28 «Записать тренировку».
    Workout,
    /// S27's help: how the bank works.
    BankHelp,
    /// S22 over S16: the grams of an item of a draft.
    DraftGrams { draft: i64, item: usize },
    /// «Разбить на дни» of a draft (S16) or a meal (S21).
    Split { target: SheetTarget },
    /// «Изменить время» of a draft or a meal, and the text sheet's «другое время».
    When { target: SheetTarget },
    /// S30: one line of a receipt (name, figures per 100 g, «не еда»).
    ReceiptLine { receipt: i64, line: i32 },
    /// S31's pencil: any amount of water, 10–5 000 мл.
    WaterAmount,
    /// S26 «…» → «Записать вес».
    Weight,
    /// S12 «Задать вручную»: kcal and Б/Ж/У by hand.
    ManualTargets,
    /// S12 «Часовой пояс».
    Timezone,
    /// S32 «Записывать уверенные сами»: after how many hours.
    AutoConfirm,
    /// S35: the access of one person.
    UserAccess { id: i64 },
    /// S33: the time of a reminder.
    ReminderTime {
        target: crate::screens::settings::reminders::TimeTarget,
    },
    /// S33 «+ Добавить время».
    AddReminder,
    /// S01 «Сменить» / «Выбрать сервер», S32 «Сменить сервер», a join link: «Свой сервер».
    Server,
    /// S01 of a server in local mode: the invite entry.
    Redeem,
    /// S35 «Пригласить» (local mode): a new invite and its code.
    CreateInvite,
    /// S35 «Новый вход для себя» (local mode; also «Выйти?» of S32): a code into the administrator's own account.
    NewLogin,
    /// S42 «Добавить продукт» over S16 / S21: the search of known products and «Ввести вручную» (ADR-0004).
    AddFood { target: SheetTarget },
    /// S22 «Новый продукт» (from S42): the item's name, weight and figures, «Добавить».
    NewItem { target: SheetTarget },
    /// S16 «…» → «Переименовать»: the draft's title.
    Rename { draft: i64 },
    /// S16 «…» → «Отделить фото»: the photos added by hand, each join with «Отделить».
    Detach { draft: i64 },
    /// S44 «Новая ёмкость» (`None`) or a container of the list: the photo, the AI's suggestion, the fields.
    Container {
        target: Option<hz_core::containers::Ref>,
    },
    /// S45 «Сколько выпил»: a share or an amount of a container.
    ContainerAmount { target: hz_core::containers::Ref },
    /// S46 «Сообщить о проблеме» (ADR-0006): the text, the screenshot, the app's details.
    Feedback,
}

/// What a sheet of S16 / S21 / S19 acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SheetTarget {
    Draft(i64),
    Meal(i64),
    /// The text sheet of S19.
    Text,
}

impl Sheet {
    pub fn title(&self) -> &'static str {
        match self {
            Sheet::Add => t!("Что добавим?", "What are we adding?"),
            Sheet::Text => t!("Напиши, что съел", "Type what you ate"),
            Sheet::Voice => t!("Наговори, что съел", "Say what you ate"),
            Sheet::Grams { .. } | Sheet::DraftGrams { .. } => t!("Позиция", "Item"),
            Sheet::AddFood { .. } => t!("Добавить продукт", "Add food"),
            Sheet::NewItem { .. } => t!("Новый продукт", "New item"),
            Sheet::Rename { .. } => t!("Переименовать", "Rename"),
            Sheet::Detach { .. } => t!("Отделить фото", "Split off photos"),
            Sheet::Workout => t!("Записать тренировку", "Log a workout"),
            Sheet::BankHelp => t!("Как работает банк", "How the bank works"),
            Sheet::Split { .. } => t!("Разбить на дни", "Split across days"),
            Sheet::When { .. } => t!("Когда это было?", "When was this?"),
            Sheet::ReceiptLine { .. } => t!("Строка чека", "Receipt line"),
            Sheet::WaterAmount => t!("Сколько выпил?", "How much did you drink?"),
            Sheet::Weight => t!("Записать вес", "Log weight"),
            Sheet::ManualTargets => t!("Задать вручную", "Set manually"),
            Sheet::Timezone => t!("Часовой пояс", "Time zone"),
            Sheet::AutoConfirm => t!("Записывать сами", "Auto-log"),
            Sheet::UserAccess { .. } => t!("Доступ", "Access"),
            Sheet::ReminderTime { .. } => t!("Время", "Time"),
            Sheet::AddReminder => t!("Новое напоминание", "New reminder"),
            Sheet::Server => t!("Свой сервер", "Your own server"),
            Sheet::Redeem => t!("Вход по приглашению", "Sign in with an invite"),
            Sheet::CreateInvite => t!("Пригласить", "Invite"),
            Sheet::NewLogin => t!("Новый вход", "New sign-in"),
            Sheet::Container { target: None } => t!("Новая ёмкость", "New container"),
            Sheet::Container { .. } => t!("Ёмкость", "Container"),
            Sheet::ContainerAmount { .. } => t!("Сколько выпил", "How much"),
            Sheet::Feedback => t!("Сообщить о проблеме", "Report a problem"),
        }
    }

    /// The sheets of the login screen (shown while signed out; every other sheet only inside the app).
    pub fn signed_out(&self) -> bool {
        matches!(self, Sheet::Server | Sheet::Redeem)
    }

    /// The sheet draws its own title row (the board's headers differ: «Отмена» on S20, the item's name on
    /// S22, S28 turns into «Когда это было?»); the shell draws only the grab.
    pub fn own_header(&self) -> bool {
        !matches!(
            self,
            Sheet::BankHelp
                | Sheet::WaterAmount
                | Sheet::Weight
                | Sheet::ManualTargets
                | Sheet::Timezone
                | Sheet::AutoConfirm
                | Sheet::UserAccess { .. }
                | Sheet::ReminderTime { .. }
                | Sheet::AddReminder
                | Sheet::Server
                | Sheet::Redeem
                | Sheet::CreateInvite
                | Sheet::NewLogin
                | Sheet::Rename { .. }
                | Sheet::Detach { .. }
        )
    }
}

/// The spec's screen numbers: what the gallery renders, one PNG each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScreenId {
    S01,
    /// «Свой сервер»: a server found (local mode, https).
    S01b,
    /// «Свой сервер»: no answer.
    S01c,
    /// «Свой сервер»: a home server over plain HTTP, with the warning.
    S01d,
    /// S01 on a server in local mode: «Войти по приглашению».
    S01e,
    /// The invite entry.
    S01f,
    /// S01 of a build without its own server: «Выбрать сервер».
    S01g,
    /// «Свой сервер»: something else answers there — not a «Хватит жрать» server.
    S01h,
    /// «Свой сервер»: the server no longer serves this app — update it.
    S01i,
    /// «Свой сервер»: its certificate is not trusted.
    S01j,
    /// «Свой сервер»: plain HTTP to the internet, refused under the field.
    S01k,
    /// The invite entry: a code refused, in the server's words.
    S01l,
    /// «Свой сервер»: a development server (no login) at home — the warning and «Подключиться без входа».
    S01m,
    S02,
    S02b,
    S03,
    /// S03 on a self-hosted server: its AI provider and operator.
    S03b,
    S04,
    S05,
    S06,
    S07,
    S08,
    S09,
    S10,
    S11,
    S12,
    S13,
    S14,
    /// «Нашлось» with a water-only draft (ADR-0005 §6.5): «Записать воду · 750 мл», «Не пил».
    S14b,
    /// «Нашлось» with a receipt on top and a photo that turned out to be no food.
    S14c,
    /// «Нашлось» while everything is still on its way.
    S14d,
    S15,
    S16,
    /// S16 with chips that apply at once, photos added by hand and the undo toast of an instant edit (ADR-0004).
    S16b,
    S17,
    /// S17 scrolled into the feed of the days before.
    S17b,
    /// The feed's end on its way: the loading row.
    S17c,
    /// The feed's end: where the diary begins.
    S17d,
    /// The end of today: «Съедено» and «Что приготовить на 905 ккал? ›».
    S17e,
    S18,
    S19,
    S20,
    S21,
    S22,
    /// S22 «Позиция» over S16: a draft's item with its figures typed by hand.
    S22b,
    S23,
    S24,
    S25,
    S26,
    S27,
    S28,
    S29,
    S30,
    S31,
    /// S31 of a person without containers: «Сфотографируй свою бутылку или стакан» (ADR-0005).
    S31b,
    S32,
    /// S32's «Сменить сервер?».
    S32b,
    /// S32's «Выйти?» on a server in local mode, for an administrator: the way back is a code.
    S32c,
    /// S32 with «Удалять фото записанных приёмов из галереи» on and its counter.
    S32d,
    /// S32 on an Android 8–10 phone: that row off, «нужен Android 11 или новее».
    S32e,
    /// S32 with the gallery search off: «Удалять фото…» waits for it.
    S32f,
    S33,
    S34,
    S35,
    /// S35 on a server in local mode: «Пригласить» and the open invites.
    S35b,
    /// The invite sheet: a name and the admin switch.
    S35c,
    /// The invite sheet: the new code, «Поделиться ссылкой», «Скопировать код».
    S35d,
    /// S35 on a server in local mode without open invites.
    S35e,
    /// A person's sheet on a server in local mode: a new login into their account is the operator's.
    S35f,
    /// «Новый вход для себя»: the code into your own account.
    S35g,
    S36,
    S37,
    S38,
    S39,
    S40,
    /// «Что приготовить»: the remainder, «Из купленного», the composer.
    S41,
    /// «Что приготовить»: the answer to what is at home, and the follow-up composer.
    S41b,
    /// «Добавить продукт»: the frequent products of the person's history (ADR-0004).
    S42,
    /// S42 → S22 «Новый продукт»: a product picked, at its usual portion.
    S42b,
    /// «Ёмкости» (ADR-0005): the containers, their order, the default one.
    S43,
    /// «Ёмкости»: one picked up to move with «Выше» / «Ниже».
    S43b,
    /// «Ёмкости» without any.
    S43c,
    /// «Новая ёмкость»: the camera and the gallery.
    S44,
    /// «Новая ёмкость»: the photo is in, «Смотрю на ёмкость…».
    S44b,
    /// «Новая ёмкость»: the AI's name, volume and features filled in.
    S44c,
    /// A container of the list in the editor: «Переснять», «Удалить ёмкость».
    S44d,
    /// «Новая ёмкость» without the AI consent: the photo stays, the fields are filled by hand.
    S44e,
    /// «Сколько выпил»: a share of a container.
    S45,
    /// «Сообщить о проблеме» (ADR-0006): the text, the screenshot, the details folded.
    S46,
    /// «Сообщить о проблеме?»: the question after a shake.
    S46b,
    /// The sheet with the details unfolded.
    S46c,
    /// The sheet without a screenshot.
    S46d,
    /// «Отзывы»: the admin's list of reports.
    S47,
    /// One report: the text, the screenshot, the details.
    S47b,
    /// «Отзывы» without new ones.
    S47c,
    /// The tour, card 1: photos find themselves.
    S48a,
    /// The tour, card 2: corrections.
    S48b,
    /// The tour, card 3: water and containers.
    S48c,
    /// The tour, card 4: the day and the history.
    S48d,
    /// The tour, card 5: report a problem by shaking.
    S48e,
    /// The tour's card 3 on a server without containers (the board's S48c′).
    S48f,
    /// The tour's card 5 without a shake (S48e′).
    S48g,
    /// The tour's card 5 on a server without reports (S48e″).
    S48h,
    /// The tour's card 1 when the gallery is not searched (auto-import off, no photo access; S48a′).
    S48i,
}

impl ScreenId {
    pub const ALL: &'static [ScreenId] = &[
        ScreenId::S01,
        ScreenId::S01b,
        ScreenId::S01c,
        ScreenId::S01d,
        ScreenId::S01e,
        ScreenId::S01f,
        ScreenId::S01g,
        ScreenId::S01h,
        ScreenId::S01i,
        ScreenId::S01j,
        ScreenId::S01k,
        ScreenId::S01l,
        ScreenId::S01m,
        ScreenId::S02,
        ScreenId::S02b,
        ScreenId::S03,
        ScreenId::S03b,
        ScreenId::S04,
        ScreenId::S05,
        ScreenId::S06,
        ScreenId::S07,
        ScreenId::S08,
        ScreenId::S09,
        ScreenId::S10,
        ScreenId::S11,
        ScreenId::S12,
        ScreenId::S13,
        ScreenId::S14,
        ScreenId::S14b,
        ScreenId::S14c,
        ScreenId::S14d,
        ScreenId::S15,
        ScreenId::S16,
        ScreenId::S16b,
        ScreenId::S17,
        ScreenId::S17b,
        ScreenId::S17c,
        ScreenId::S17d,
        ScreenId::S17e,
        ScreenId::S18,
        ScreenId::S19,
        ScreenId::S20,
        ScreenId::S21,
        ScreenId::S22,
        ScreenId::S22b,
        ScreenId::S23,
        ScreenId::S24,
        ScreenId::S25,
        ScreenId::S26,
        ScreenId::S27,
        ScreenId::S28,
        ScreenId::S29,
        ScreenId::S30,
        ScreenId::S31,
        ScreenId::S31b,
        ScreenId::S32,
        ScreenId::S32b,
        ScreenId::S32c,
        ScreenId::S32d,
        ScreenId::S32e,
        ScreenId::S32f,
        ScreenId::S33,
        ScreenId::S34,
        ScreenId::S35,
        ScreenId::S35b,
        ScreenId::S35c,
        ScreenId::S35d,
        ScreenId::S35e,
        ScreenId::S35f,
        ScreenId::S35g,
        ScreenId::S36,
        ScreenId::S37,
        ScreenId::S38,
        ScreenId::S39,
        ScreenId::S40,
        ScreenId::S41,
        ScreenId::S41b,
        ScreenId::S42,
        ScreenId::S42b,
        ScreenId::S43,
        ScreenId::S43b,
        ScreenId::S43c,
        ScreenId::S44,
        ScreenId::S44b,
        ScreenId::S44c,
        ScreenId::S44d,
        ScreenId::S44e,
        ScreenId::S45,
        ScreenId::S46,
        ScreenId::S46b,
        ScreenId::S46c,
        ScreenId::S46d,
        ScreenId::S47,
        ScreenId::S47b,
        ScreenId::S47c,
        ScreenId::S48a,
        ScreenId::S48b,
        ScreenId::S48c,
        ScreenId::S48d,
        ScreenId::S48e,
        ScreenId::S48f,
        ScreenId::S48g,
        ScreenId::S48h,
        ScreenId::S48i,
    ];

    /// «S13», «S02b».
    pub fn code(self) -> &'static str {
        match self {
            ScreenId::S01 => "S01",
            ScreenId::S01b => "S01b",
            ScreenId::S01c => "S01c",
            ScreenId::S01d => "S01d",
            ScreenId::S01e => "S01e",
            ScreenId::S01f => "S01f",
            ScreenId::S01g => "S01g",
            ScreenId::S01h => "S01h",
            ScreenId::S01i => "S01i",
            ScreenId::S01j => "S01j",
            ScreenId::S01k => "S01k",
            ScreenId::S01l => "S01l",
            ScreenId::S01m => "S01m",
            ScreenId::S02 => "S02",
            ScreenId::S02b => "S02b",
            ScreenId::S03 => "S03",
            ScreenId::S03b => "S03b",
            ScreenId::S04 => "S04",
            ScreenId::S05 => "S05",
            ScreenId::S06 => "S06",
            ScreenId::S07 => "S07",
            ScreenId::S08 => "S08",
            ScreenId::S09 => "S09",
            ScreenId::S10 => "S10",
            ScreenId::S11 => "S11",
            ScreenId::S12 => "S12",
            ScreenId::S13 => "S13",
            ScreenId::S14 => "S14",
            ScreenId::S14b => "S14b",
            ScreenId::S14c => "S14c",
            ScreenId::S14d => "S14d",
            ScreenId::S15 => "S15",
            ScreenId::S16 => "S16",
            ScreenId::S16b => "S16b",
            ScreenId::S17 => "S17",
            ScreenId::S17b => "S17b",
            ScreenId::S17c => "S17c",
            ScreenId::S17d => "S17d",
            ScreenId::S17e => "S17e",
            ScreenId::S18 => "S18",
            ScreenId::S19 => "S19",
            ScreenId::S20 => "S20",
            ScreenId::S21 => "S21",
            ScreenId::S22 => "S22",
            ScreenId::S22b => "S22b",
            ScreenId::S23 => "S23",
            ScreenId::S24 => "S24",
            ScreenId::S25 => "S25",
            ScreenId::S26 => "S26",
            ScreenId::S27 => "S27",
            ScreenId::S28 => "S28",
            ScreenId::S29 => "S29",
            ScreenId::S30 => "S30",
            ScreenId::S31 => "S31",
            ScreenId::S31b => "S31b",
            ScreenId::S32 => "S32",
            ScreenId::S32b => "S32b",
            ScreenId::S32c => "S32c",
            ScreenId::S32d => "S32d",
            ScreenId::S32e => "S32e",
            ScreenId::S32f => "S32f",
            ScreenId::S33 => "S33",
            ScreenId::S34 => "S34",
            ScreenId::S35 => "S35",
            ScreenId::S35b => "S35b",
            ScreenId::S35c => "S35c",
            ScreenId::S35d => "S35d",
            ScreenId::S35e => "S35e",
            ScreenId::S35f => "S35f",
            ScreenId::S35g => "S35g",
            ScreenId::S36 => "S36",
            ScreenId::S37 => "S37",
            ScreenId::S38 => "S38",
            ScreenId::S39 => "S39",
            ScreenId::S40 => "S40",
            ScreenId::S41 => "S41",
            ScreenId::S41b => "S41b",
            ScreenId::S42 => "S42",
            ScreenId::S42b => "S42b",
            ScreenId::S43 => "S43",
            ScreenId::S43b => "S43b",
            ScreenId::S43c => "S43c",
            ScreenId::S44 => "S44",
            ScreenId::S44b => "S44b",
            ScreenId::S44c => "S44c",
            ScreenId::S44d => "S44d",
            ScreenId::S44e => "S44e",
            ScreenId::S45 => "S45",
            ScreenId::S46 => "S46",
            ScreenId::S46b => "S46b",
            ScreenId::S46c => "S46c",
            ScreenId::S46d => "S46d",
            ScreenId::S47 => "S47",
            ScreenId::S47b => "S47b",
            ScreenId::S47c => "S47c",
            ScreenId::S48a => "S48a",
            ScreenId::S48b => "S48b",
            ScreenId::S48c => "S48c",
            ScreenId::S48d => "S48d",
            ScreenId::S48e => "S48e",
            ScreenId::S48f => "S48f",
            ScreenId::S48g => "S48g",
            ScreenId::S48h => "S48h",
            ScreenId::S48i => "S48i",
        }
    }

    pub fn parse(s: &str) -> Option<ScreenId> {
        let s = s.trim();
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.code().eq_ignore_ascii_case(s))
    }

    /// The file-name slug (`S13-inbox-light.png`).
    pub fn slug(self) -> &'static str {
        match self {
            ScreenId::S01 => "login",
            ScreenId::S01b => "server-found",
            ScreenId::S01c => "server-unreachable",
            ScreenId::S01d => "server-home-http",
            ScreenId::S01e => "login-invite",
            ScreenId::S01f => "invite-entry",
            ScreenId::S01g => "login-no-server",
            ScreenId::S01h => "server-not-hvatit",
            ScreenId::S01i => "server-update-app",
            ScreenId::S01j => "server-certificate",
            ScreenId::S01k => "server-http-internet",
            ScreenId::S01l => "invite-refused",
            ScreenId::S01m => "server-dev",
            ScreenId::S02 => "access-pending",
            ScreenId::S02b => "access-blocked",
            ScreenId::S03 => "consent",
            ScreenId::S03b => "consent-selfhost",
            ScreenId::S04 => "telegram",
            ScreenId::S05 => "photos-auto",
            ScreenId::S06 => "photos-limited",
            ScreenId::S07 => "photos-share",
            ScreenId::S08 => "health",
            ScreenId::S09 => "notifications",
            ScreenId::S10 => "targets-about",
            ScreenId::S11 => "targets-activity",
            ScreenId::S12 => "targets-result",
            ScreenId::S13 => "inbox",
            ScreenId::S14 => "inbox-states",
            ScreenId::S14b => "inbox-water",
            ScreenId::S14c => "inbox-receipt",
            ScreenId::S14d => "inbox-reading",
            ScreenId::S15 => "inbox-empty",
            ScreenId::S16 => "draft",
            ScreenId::S16b => "draft-instant",
            ScreenId::S17 => "today",
            ScreenId::S17b => "today-feed",
            ScreenId::S17c => "today-feed-loading",
            ScreenId::S17d => "today-feed-start",
            ScreenId::S17e => "today-end",
            ScreenId::S18 => "today-morning",
            ScreenId::S19 => "add-sheet",
            ScreenId::S20 => "voice-sheet",
            ScreenId::S21 => "meal",
            ScreenId::S22 => "grams-sheet",
            ScreenId::S22b => "item-sheet",
            ScreenId::S23 => "history",
            ScreenId::S24 => "day",
            ScreenId::S25 => "charts",
            ScreenId::S26 => "charts-weight",
            ScreenId::S27 => "bank",
            ScreenId::S28 => "workout-sheet",
            ScreenId::S29 => "receipts",
            ScreenId::S30 => "receipt",
            ScreenId::S31 => "water",
            ScreenId::S31b => "water-no-containers",
            ScreenId::S32 => "settings",
            ScreenId::S32b => "settings-change-server",
            ScreenId::S32c => "settings-logout-local",
            ScreenId::S32d => "settings-gallery-cleanup",
            ScreenId::S32e => "settings-gallery-cleanup-android10",
            ScreenId::S32f => "settings-gallery-cleanup-no-search",
            ScreenId::S33 => "reminders",
            ScreenId::S34 => "delete-account",
            ScreenId::S35 => "admin-users",
            ScreenId::S35b => "admin-invites",
            ScreenId::S35c => "invite-sheet",
            ScreenId::S35d => "invite-code",
            ScreenId::S35e => "admin-invites-empty",
            ScreenId::S35f => "user-sheet-local",
            ScreenId::S35g => "new-login-code",
            ScreenId::S36 => "admin-announce",
            ScreenId::S37 => "ios-lock",
            ScreenId::S38 => "ios-expanded",
            ScreenId::S39 => "android-shade",
            ScreenId::S40 => "splash",
            ScreenId::S41 => "recipe",
            ScreenId::S41b => "recipe-answer",
            ScreenId::S42 => "add-food",
            ScreenId::S42b => "new-item",
            ScreenId::S43 => "containers",
            ScreenId::S43b => "containers-moving",
            ScreenId::S43c => "containers-empty",
            ScreenId::S44 => "container-new",
            ScreenId::S44b => "container-looking",
            ScreenId::S44c => "container-suggested",
            ScreenId::S44d => "container-edit",
            ScreenId::S44e => "container-no-consent",
            ScreenId::S45 => "container-amount",
            ScreenId::S46 => "feedback",
            ScreenId::S46b => "feedback-shake",
            ScreenId::S46c => "feedback-details",
            ScreenId::S46d => "feedback-no-screenshot",
            ScreenId::S47 => "admin-feedback",
            ScreenId::S47b => "admin-report",
            ScreenId::S47c => "admin-feedback-empty",
            ScreenId::S48a => "tour-photos",
            ScreenId::S48b => "tour-fixes",
            ScreenId::S48c => "tour-water",
            ScreenId::S48d => "tour-day",
            ScreenId::S48e => "tour-report",
            ScreenId::S48f => "tour-water-no-containers",
            ScreenId::S48g => "tour-report-no-shake",
            ScreenId::S48h => "tour-report-no-feedback",
            ScreenId::S48i => "tour-photos-manual",
        }
    }

    /// Where the screen lives: its route, the tab under it, and the sheet over it.
    pub fn place(self) -> (Route, Option<Sheet>) {
        use ScreenId::*;
        match self {
            S01 | S01e | S01g => (Route::Login, None),
            S01b | S01c | S01d | S01h | S01i | S01j | S01k | S01m => {
                (Route::Login, Some(Sheet::Server))
            }
            S01f | S01l => (Route::Login, Some(Sheet::Redeem)),
            S02 => (Route::AccessPending, None),
            S02b => (Route::AccessBlocked, None),
            S03 | S03b => (Route::Consent, None),
            // The board's S04: the key just pasted (as the link `…/link?code=` fills it in), its preview shown.
            S04 => (
                Route::Telegram {
                    code: Some(crate::screens::settings::mock::KEY.into()),
                },
                None,
            ),
            S05 => (Route::PhotosAuto, None),
            S06 => (Route::PhotosLimited { denied: false }, None),
            S07 => (Route::PhotosShare, None),
            S08 => (Route::Health, None),
            S09 => (Route::NotificationsPrimer, None),
            S10 => (Route::Targets(TargetsStep::About), None),
            S11 => (Route::Targets(TargetsStep::Activity), None),
            S12 => (Route::Targets(TargetsStep::Result), None),
            S13 | S14 | S14b | S14c | S14d | S15 => (Route::Inbox, None),
            S16 | S16b => (Route::Draft { id: 102 }, None),
            S17 | S17b | S17c | S17d | S17e | S18 => (Route::Today, None),
            S19 => (Route::Today, Some(Sheet::Add)),
            S20 => (Route::Today, Some(Sheet::Voice)),
            S21 => (Route::Meal { id: 3 }, None),
            S22 => (
                Route::Meal { id: 3 },
                Some(Sheet::Grams { meal: 3, item: 3 }),
            ),
            S22b => (
                Route::Draft { id: 102 },
                Some(Sheet::DraftGrams {
                    draft: 102,
                    item: 1,
                }),
            ),
            S42 => (
                Route::Draft { id: 102 },
                Some(Sheet::AddFood {
                    target: SheetTarget::Draft(102),
                }),
            ),
            S42b => (
                Route::Draft { id: 102 },
                Some(Sheet::NewItem {
                    target: SheetTarget::Draft(102),
                }),
            ),
            S23 => (Route::History, None),
            S24 => (
                Route::Day {
                    date: jiff::civil::date(2026, 12, 25),
                },
                None,
            ),
            S25 | S26 => (Route::Charts, None),
            S27 => (Route::Bank, None),
            S28 => (Route::Bank, Some(Sheet::Workout)),
            S29 => (Route::Receipts, None),
            S30 => (Route::Receipt { id: 1 }, None),
            S31 | S31b => (Route::Water, None),
            S43 | S43b | S43c => (Route::Containers, None),
            S44 | S44b | S44c | S44e => (Route::Water, Some(Sheet::Container { target: None })),
            S44d => (
                Route::Containers,
                Some(Sheet::Container {
                    target: Some(hz_core::containers::Ref::Id(
                        crate::screens::water::mock::GREEN,
                    )),
                }),
            ),
            S45 => (
                Route::Water,
                Some(Sheet::ContainerAmount {
                    target: hz_core::containers::Ref::Id(crate::screens::water::mock::GREEN),
                }),
            ),
            S32 | S32b | S32c | S32d | S32e | S32f => (Route::Settings, None),
            S33 => (Route::Reminders, None),
            S34 => (Route::DeleteAccount, None),
            S35 | S35b | S35e => (Route::AdminUsers, None),
            S35c | S35d => (Route::AdminUsers, Some(Sheet::CreateInvite)),
            S35f => (
                Route::AdminUsers,
                Some(Sheet::UserAccess {
                    id: crate::screens::settings::mock::MAMA,
                }),
            ),
            S35g => (Route::AdminUsers, Some(Sheet::NewLogin)),
            S36 => (Route::AdminAnnounce, None),
            S37 => (Route::System(SystemPreview::IosLock), None),
            S38 => (Route::System(SystemPreview::IosExpanded), None),
            S39 => (Route::System(SystemPreview::AndroidShade), None),
            S40 => (Route::Splash, None),
            S41 | S41b => (Route::Recipe, None),
            S46 | S46c | S46d => (Route::Settings, Some(Sheet::Feedback)),
            S46b => (Route::Today, None),
            S47 | S47c => (Route::AdminFeedback, None),
            S47b => (
                Route::AdminReport {
                    id: crate::screens::feedback::mock::REPORT,
                },
                None,
            ),
            S48a | S48b | S48c | S48d | S48e | S48f | S48g | S48h | S48i => (Route::Tour, None),
        }
    }

    /// The tab and the stack the board's screen sits on, the way a person gets there: what the back labels
    /// name. A tab root has an empty stack; a pushed screen without a path of its own sits on «Сегодня».
    pub fn stack(self) -> (Tab, Vec<Route>) {
        use ScreenId::*;
        let (route, _) = self.place();
        if let Some(t) = route.tab() {
            return (t, vec![]);
        }
        match self {
            S16 | S16b | S22b | S42 | S42b => (Tab::Inbox, vec![route]),
            S29 => (Tab::Today, vec![Route::Settings, route]),
            S30 => (Tab::Today, vec![Route::Settings, Route::Receipts, route]),
            S43 | S43b | S43c | S44d => (Tab::Today, vec![Route::Settings, route]),
            S46 | S46c | S46d => (Tab::Today, vec![Route::Settings]),
            S47 | S47c => (Tab::Today, vec![Route::Settings, Route::AdminUsers, route]),
            S47b => (
                Tab::Today,
                vec![
                    Route::Settings,
                    Route::AdminUsers,
                    Route::AdminFeedback,
                    route,
                ],
            ),
            _ => (Tab::Today, vec![route]),
        }
    }

    /// The clock of the mock at this screen (the status bar of the gallery).
    pub fn time(self) -> &'static str {
        use ScreenId::*;
        match self {
            S01 | S01b | S01c | S01d | S01e | S01f | S01g | S01h | S01i | S01j | S01k | S01l
            | S01m => "08:12",
            S02 => "08:13",
            S02b => "08:13",
            S03 | S03b => "08:14",
            S04 => "08:16",
            S05 | S07 => "08:17",
            S06 => "08:18",
            S08 => "08:19",
            S09 => "08:20",
            S10 => "08:22",
            S11 => "08:23",
            S12 => "08:24",
            S13 => "13:24",
            S14 | S14d => "20:10",
            S14c | S15 => "21:40",
            S16 | S16b | S22b | S42 | S42b => "13:31",
            S17 | S17b | S17c | S17d | S17e => "13:40",
            S18 => "08:05",
            S19 => "13:40",
            S20 => "19:52",
            S21 | S22 => "13:44",
            S23 => "13:42",
            S24 => "13:43",
            S25 => "21:05",
            S26 => "21:06",
            S27 | S28 => "13:45",
            S29 => "20:20",
            S30 => "20:21",
            S31 | S31b | S45 | S14b => "13:46",
            S44 | S44b | S44c | S44e => "13:47",
            S43 | S43b | S43c | S44d => "13:51",
            S32 | S32b | S32c | S32d | S32e | S32f => "13:50",
            S33 => "13:52",
            S34 => "13:53",
            S35 | S35b | S35c | S35d | S35e | S35f | S35g => "13:55",
            S36 => "13:57",
            S37 | S38 | S39 => "13:30",
            S40 => "08:12",
            S41 | S41b => "13:41",
            S46 | S46c | S46d => "13:50",
            S46b => "13:40",
            S47 | S47b | S47c => "13:58",
            S48a | S48b | S48c | S48d | S48e | S48f | S48g | S48h | S48i => "08:25",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_has_a_unique_code_and_slug() {
        assert_eq!(
            ScreenId::ALL.len(),
            104,
            "S01–S41, S02b, the twenty-one states of ADR-0002, the four of the day feed, S41b, the three of the \
             gallery cleanup (S32d–f), the four of ADR-0004 (S16b, S22b, S42, S42b), the eleven of ADR-0005 \
             (S14b, S31b, S43–S43c, S44–S44e, S45) and the sixteen of ADR-0006 (S46–S46d, S47–S47c, S48a–S48i), \
             S14c and S14d of the deck"
        );
        let mut codes: Vec<_> = ScreenId::ALL.iter().map(|s| s.code()).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), 104);
        let mut slugs: Vec<_> = ScreenId::ALL.iter().map(|s| s.slug()).collect();
        slugs.sort();
        slugs.dedup();
        assert_eq!(slugs.len(), 104);
        assert_eq!(ScreenId::parse("s01b"), Some(ScreenId::S01b));
        assert_eq!(ScreenId::parse("s13"), Some(ScreenId::S13));
        assert_eq!(ScreenId::parse("S02b"), Some(ScreenId::S02b));
        assert_eq!(ScreenId::parse("S99"), None);
    }

    #[test]
    fn tab_roots_carry_the_tab_bar() {
        for t in Tab::ALL {
            assert_eq!(t.root().tab(), Some(t));
        }
        assert_eq!(Route::Draft { id: 1 }.tab(), None);
        assert!(Route::Login.full_bleed() && !Route::Inbox.full_bleed());
    }
}
