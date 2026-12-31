//! View-models of the account screens (DESIGN.md S02–S12, S32–S36) and the rules the spec fixes for them: the body
//! profile and the bot's formulas of its targets (`internal/profile`: Mifflin–St Jeor × PAL × goal, protein
//! 1,8 g/kg, fat 27 %, fiber 14 g per 1 000 kcal, water 33 ml/kg), the person and their device, the Telegram key,
//! the onboarding steps, and the people and server state administrators see. Plain data: the wiring step maps
//! `hz_core::pb` onto it, the mock fills it with the numbers of `tools/data.py`.

use hz_core::{
    platform::{NotifyAccess, PhotoAccess},
    storage::{ClockTime, HealthSettings, ReminderSettings},
};
use jiff::civil::Date;

use crate::{
    design::ThemeChoice,
    fmt::{self, Clock, MINUS, NBSP, Plural, count, forms, plural_of, words},
    i18n::{Locale, current},
    shell::routes::Route,
};

/// A text in both languages kept in a `const` (where `t!` cannot be): it reads in the current language wherever a
/// `&str`, a `Display` or a `SharedString` is expected («Лёгкий» / «Light»).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bi(pub &'static str, pub &'static str);

impl Bi {
    pub fn get(self) -> &'static str {
        current().pick(self.0, self.1)
    }
}

impl std::ops::Deref for Bi {
    type Target = str;
    fn deref(&self) -> &str {
        self.get()
    }
}

impl std::fmt::Display for Bi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.get())
    }
}

impl From<Bi> for gpui::SharedString {
    fn from(b: Bi) -> Self {
        b.get().into()
    }
}

// ---------------------------------------------------------------- the profile and its targets

/// «Пол»: the formula of the basal rate depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sex {
    Male,
    Female,
}

impl Sex {
    pub const ALL: [Sex; 2] = [Sex::Male, Sex::Female];

    pub fn label(self) -> &'static str {
        match self {
            Sex::Male => t!("Мужской", "Male"),
            Sex::Female => t!("Женский", "Female"),
        }
    }
}

/// «Что хочется?»: the goal factor of the bot (`profile.Compute`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    LoseMild,
    Lose,
    LoseHard,
    Maintain,
    Gain,
}

impl Goal {
    pub const ALL: [Goal; 5] = [
        Goal::LoseMild,
        Goal::Lose,
        Goal::LoseHard,
        Goal::Maintain,
        Goal::Gain,
    ];

    pub fn factor(self) -> f64 {
        match self {
            Goal::LoseMild => 0.90,
            Goal::Lose => 0.85,
            Goal::LoseHard => 0.75,
            Goal::Maintain => 1.0,
            Goal::Gain => 1.10,
        }
    }

    /// The change of the norm against the expenditure, in percent: −10, −15, −25, 0, +10.
    pub fn percent(self) -> i64 {
        ((self.factor() - 1.0) * 100.0).round() as i64
    }

    /// «похудеть мягко», «держать вес» / «lose slowly», «maintain»: the goal inside sentences.
    pub fn word(self) -> &'static str {
        match self {
            Goal::LoseMild => t!("похудеть мягко", "lose slowly"),
            Goal::Lose => t!("похудеть", "lose weight"),
            Goal::LoseHard => t!("похудеть быстро", "lose fast"),
            Goal::Maintain => t!("держать вес", "maintain"),
            Goal::Gain => t!("набрать", "gain"),
        }
    }

    /// The chip of S11: «Похудеть мягко −10 %», «Держать вес».
    pub fn chip(self) -> String {
        let word = fmt::capitalize(self.word());
        match self.percent() {
            0 => word,
            p => format!("{word} {}", signed_percent(p)),
        }
    }

    /// The goal in the profile line of Settings: «похудеть −15 %».
    pub fn short(self) -> String {
        match self.percent() {
            0 => self.word().to_string(),
            p => format!("{} {}", self.word(), signed_percent(p)),
        }
    }
}

/// «−15 %», «+10 %» / «−15%», «+10%».
pub fn signed_percent(p: i64) -> String {
    let n = if p > 0 {
        format!("+{}", fmt::int(p))
    } else {
        fmt::int(p)
    };
    tf!("{n}{NBSP}%", "{n}%")
}

/// A physical activity level: the word, its factor (PAL) and an example, as in the bot's wizard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Activity {
    pub word: Bi,
    pub factor: f64,
    pub example: Bi,
}

/// «Сколько двигаешься?».
pub const ACTIVITIES: [Activity; 5] = [
    Activity {
        word: Bi("Сидячий", "Sedentary"),
        factor: 1.2,
        example: Bi("офис, мало хожу", "office, little walking"),
    },
    Activity {
        word: Bi("Лёгкий", "Light"),
        factor: 1.4,
        example: Bi(
            "прогулки, 1–2\u{00A0}тренировки в неделю",
            "walks, 1–2\u{00A0}workouts a week",
        ),
    },
    Activity {
        word: Bi("Средний", "Moderate"),
        factor: 1.55,
        example: Bi("3–4\u{00A0}тренировки", "3–4\u{00A0}workouts a week"),
    },
    Activity {
        word: Bi("Высокий", "High"),
        factor: 1.725,
        example: Bi("почти каждый день", "almost every day"),
    },
    Activity {
        word: Bi("Очень высокий", "Very high"),
        factor: 1.9,
        example: Bi("физическая работа или спорт", "physical work or sports"),
    },
];

/// The bot's default activity when none is set.
pub const DEFAULT_PAL: f64 = 1.4;

/// The level a factor belongs to, by the bot's thresholds (`profile.ActivityRu`).
pub fn activity_of(pal: f64) -> &'static Activity {
    let i = if pal <= 1.25 {
        0
    } else if pal <= 1.4 {
        1
    } else if pal <= 1.6 {
        2
    } else if pal <= 1.8 {
        3
    } else {
        4
    };
    &ACTIVITIES[i]
}

/// «×1,4», «×1,725».
pub fn factor_text(pal: f64) -> String {
    format!("×{}", fmt::decimal(pal, 3))
}

/// The body profile (`Profile` of the API). A field the person has not filled in yet is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub sex: Option<Sex>,
    pub age: Option<i32>,
    pub height_cm: Option<i32>,
    pub weight_kg: Option<f64>,
    pub pal: f64,
    pub goal: Option<Goal>,
    /// «Брать вес из Здоровья»: the norm is recomputed after a weigh-in.
    pub weight_from_health: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            sex: None,
            age: None,
            height_cm: None,
            weight_kg: None,
            pal: DEFAULT_PAL,
            goal: None,
            weight_from_health: false,
        }
    }
}

impl Profile {
    /// «180 см · 84 кг · 41 год · похудеть −15 %» / «180 cm · 84 kg · 41 years · lose weight −15%» (Settings),
    /// what is known of it.
    pub fn line(&self) -> String {
        let mut parts = vec![];
        if let Some(h) = self.height_cm {
            parts.push(format!("{}{NBSP}{}", fmt::int(h as i64), t!("см", "cm")));
        }
        if let Some(w) = self.weight_kg {
            parts.push(fmt::kg(w));
        }
        if let Some(a) = self.age {
            parts.push(count(a as i64, YEARS));
        }
        if let Some(g) = self.goal {
            parts.push(g.short());
        }
        parts.join(" · ")
    }
}

/// «год / года / лет».
pub const YEARS: fmt::Forms = forms(["год", "года", "лет"], ["year", "years"]);

/// Validation of the first wizard step, in «ты» (the server answers the same for out-of-range values).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AboutErrors {
    pub sex: Option<&'static str>,
    pub age: Option<&'static str>,
    pub height: Option<&'static str>,
    pub weight: Option<&'static str>,
}

impl AboutErrors {
    pub fn any(&self) -> bool {
        self.sex.is_some() || self.age.is_some() || self.height.is_some() || self.weight.is_some()
    }
}

pub const AGE_RANGE: std::ops::RangeInclusive<i32> = 10..=100;
pub const HEIGHT_RANGE: std::ops::RangeInclusive<i32> = 100..=250;
pub const WEIGHT_RANGE: std::ops::RangeInclusive<f64> = 30.0..=300.0;

pub fn err_sex() -> &'static str {
    t!(
        "Укажи пол — от него зависит формула расхода.",
        "Pick your sex: the energy formula depends on it."
    )
}

pub fn err_age() -> &'static str {
    t!(
        "Возраст — от 10 до 100\u{00A0}лет.",
        "Age: from 10 to 100\u{00A0}years."
    )
}

pub fn err_height() -> &'static str {
    t!(
        "Рост — от 100 до 250\u{00A0}см.",
        "Height: from 100 to 250\u{00A0}cm."
    )
}

pub fn err_weight() -> &'static str {
    t!(
        "Вес — от 30 до 300\u{00A0}кг.",
        "Weight: from 30 to 300\u{00A0}kg."
    )
}

pub fn err_goal() -> &'static str {
    t!(
        "Выбери цель: похудеть, держать вес или набрать.",
        "Pick a goal: lose weight, keep it or gain."
    )
}

/// S10 «Дальше»: what is missing or out of range (in the language of the moment it was checked).
pub fn validate_about(p: &Profile) -> AboutErrors {
    AboutErrors {
        sex: p.sex.is_none().then(err_sex),
        age: (!p.age.is_some_and(|a| AGE_RANGE.contains(&a))).then(err_age),
        height: (!p.height_cm.is_some_and(|h| HEIGHT_RANGE.contains(&h))).then(err_height),
        weight: (!p.weight_kg.is_some_and(|w| WEIGHT_RANGE.contains(&w))).then(err_weight),
    }
}

/// A whole number typed into a field («41», « 180 »); None when it is not one.
pub fn parse_int(s: &str) -> Option<i32> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() || t.len() > 4 {
        return None;
    }
    t.parse().ok()
}

/// A weight typed with a comma or a point («84», «84,5»).
pub fn parse_decimal(s: &str) -> Option<f64> {
    let t: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == ',' { '.' } else { c })
        .collect();
    if t.is_empty() || t.len() > 6 {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The targets a profile gives (`PreviewTargets.derived`): the bot's `profile.Compute`, `FiberGoalG`, `WaterGoalML`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Derived {
    /// Basal metabolic rate (Mifflin–St Jeor), kcal.
    pub bmr: i64,
    /// Expenditure: BMR × PAL («расход»).
    pub tdee: i64,
    pub kcal: i64,
    pub protein_g: i64,
    pub fat_g: i64,
    pub carbs_g: i64,
    pub fiber_g: i64,
    pub water_ml: i64,
    pub pal: f64,
    pub goal: Goal,
}

/// Go's `math.Round` (half away from zero), as the server rounds.
fn go_round(v: f64) -> i64 {
    v.round() as i64
}

/// The bot's `FiberGoalG`: 14 g per 1 000 kcal, never below 25 g.
pub fn fiber_goal(kcal: i64) -> i64 {
    if kcal <= 0 {
        return 25;
    }
    go_round(kcal as f64 * 14.0 / 1000.0).max(25)
}

/// The bot's `WaterGoalML`: 33 ml per kg rounded down to 100 ml, never below 1 500.
pub fn water_goal(weight_kg: f64) -> i64 {
    if weight_kg <= 0.0 {
        return 2000;
    }
    let g = (weight_kg * 33.0) as i64;
    (g - g % 100).max(1500)
}

/// The numbers of a complete profile; None while something is missing.
pub fn derive(p: &Profile) -> Option<Derived> {
    let (sex, age, height, weight, goal) = (p.sex?, p.age?, p.height_cm?, p.weight_kg?, p.goal?);
    let base = 10.0 * weight + 6.25 * height as f64 - 5.0 * age as f64;
    let bmr = match sex {
        Sex::Male => base + 5.0,
        Sex::Female => base - 161.0,
    };
    let pal = if p.pal > 0.0 { p.pal } else { DEFAULT_PAL };
    let tdee = bmr * pal;
    let kcal = tdee * goal.factor();
    let protein = weight * 1.8;
    let fat = kcal * 0.27 / 9.0;
    let carbs = ((kcal - protein * 4.0 - fat * 9.0) / 4.0).max(0.0);
    let kcal_i = go_round(kcal);
    Some(Derived {
        bmr: go_round(bmr),
        tdee: go_round(tdee),
        kcal: kcal_i,
        protein_g: go_round(protein),
        fat_g: go_round(fat),
        carbs_g: go_round(carbs),
        fiber_g: fiber_goal(kcal_i),
        water_ml: water_goal(weight),
        pal,
        goal,
    })
}

impl Derived {
    /// «Обмен 1 765 × 1,4 (лёгкий) = расход 2 471» / «Base 1,765 × 1.4 (light) = burn 2,471».
    pub fn bmr_line(&self) -> String {
        let (bmr, pal, level, tdee) = (
            fmt::int(self.bmr),
            fmt::decimal(self.pal, 3),
            activity_of(self.pal).word.to_lowercase(),
            fmt::int(self.tdee),
        );
        tf!(
            "Обмен {bmr} × {pal} ({level}) = расход {tdee}",
            "BMR {bmr} × {pal} ({level}) = burn {tdee}"
        )
    }

    /// «Расход 2 471 − 15 % (похудеть) = » / «Burn 2,471 − 15% (lose weight) = » and «2 100 ккал» (the result is
    /// set apart).
    pub fn goal_line(&self) -> (String, String) {
        let p = self.goal.percent();
        let (tdee, goal) = (fmt::int(self.tdee), self.goal.word());
        let head = if p == 0 {
            tf!("Расход {tdee} ({goal}) = ", "Burn {tdee} ({goal}) = ")
        } else {
            let sign = if p < 0 { MINUS } else { '+' };
            let pct = p.abs();
            tf!(
                "Расход {tdee} {sign} {pct}{NBSP}% ({goal}) = ",
                "Burn {tdee} {sign} {pct}% ({goal}) = "
            )
        };
        (head, fmt::kcal(self.kcal as f64))
    }

    /// «14 г на 1 000 ккал» / «14 g per 1,000 kcal», or the floor when it applies.
    pub fn fiber_note(&self) -> String {
        let (g, kcal) = (fmt::units::g(), fmt::units::kcal());
        if go_round(self.kcal as f64 * 14.0 / 1000.0) < 25 {
            tf!("не меньше 25{NBSP}{g}", "at least 25{NBSP}{g}")
        } else {
            let thousand = fmt::int(1000);
            tf!(
                "14{NBSP}{g} на {thousand}{NBSP}{kcal}",
                "14{NBSP}{g} per {thousand}{NBSP}{kcal}"
            )
        }
    }

    /// «33 мл на кг» / «33 ml per kg», or the floor when it applies.
    pub fn water_note(&self) -> String {
        let (ml, kg) = (fmt::units::ml(), fmt::units::kg());
        if self.water_ml <= 1500 {
            let l = fmt::liters(1500);
            tf!("не меньше {l}", "at least {l}")
        } else {
            tf!("33{NBSP}{ml} на {kg}", "33{NBSP}{ml} per {kg}")
        }
    }
}

/// The day's targets as saved (`DailyTargets` + fiber and water), computed or set by hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Targets {
    pub kcal: i64,
    pub protein_g: i64,
    pub fat_g: i64,
    pub carbs_g: i64,
    pub fiber_g: i64,
    pub water_ml: i64,
    /// «Задать вручную»: the next profile save replaces them.
    pub manual: bool,
}

impl From<Derived> for Targets {
    fn from(d: Derived) -> Self {
        Self {
            kcal: d.kcal,
            protein_g: d.protein_g,
            fat_g: d.fat_g,
            carbs_g: d.carbs_g,
            fiber_g: d.fiber_g,
            water_ml: d.water_ml,
            manual: false,
        }
    }
}

/// «Задать вручную»: kcal and Б/Ж/У (`SetManualTargets`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ManualTargets {
    pub kcal: i64,
    pub protein_g: i64,
    pub fat_g: i64,
    pub carbs_g: i64,
}

/// The wizard of S10–S12: the profile being edited and the server's preview of its numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wizard {
    pub draft: Profile,
    pub errors: AboutErrors,
    pub goal_error: Option<&'static str>,
    /// `PreviewTargets` for `draft` (dropped when the draft changes).
    pub preview: Option<Derived>,
}

impl Wizard {
    /// The numbers S12 shows: the server's preview, else the local formulas.
    pub fn derived(&self) -> Option<Derived> {
        self.preview.or_else(|| derive(&self.draft))
    }
}

// ---------------------------------------------------------------- the person, the link, the device

/// The time zone of the diary (`Me.timezone`).
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub iana: String,
    /// «как на телефоне»: follows the phone when it travels.
    pub follows_phone: bool,
}

/// The bot's quick-pick zones (`internal/bot/commands.go` timezoneOptions).
pub const ZONES: [(&str, &str); 10] = [
    ("Europe/Berlin", "Берлин"),
    ("Europe/Moscow", "Москва"),
    ("Europe/Kyiv", "Киев"),
    ("Europe/London", "Лондон"),
    ("Europe/Madrid", "Мадрид"),
    ("Europe/Istanbul", "Стамбул"),
    ("Asia/Yerevan", "Ереван"),
    ("Asia/Tbilisi", "Тбилиси"),
    ("Asia/Dubai", "Дубай"),
    ("Asia/Bangkok", "Бангкок"),
];

/// The English names of [`ZONES`]' cities, in the same order.
const ZONE_CITIES_EN: [&str; 10] = [
    "Berlin", "Moscow", "Kyiv", "London", "Madrid", "Istanbul", "Yerevan", "Tbilisi", "Dubai",
    "Bangkok",
];

/// «Берлин» / «Berlin» for a zone of the list, the city of the IANA name otherwise («New York»). Screens show a
/// city of [`ZONES`] through this, not the list's own Russian word.
pub fn zone_city(iana: &str) -> String {
    ZONES
        .iter()
        .position(|(z, _)| *z == iana)
        .map(|i| current().pick(ZONES[i].1, ZONE_CITIES_EN[i]).to_string())
        .unwrap_or_else(|| iana.rsplit('/').next().unwrap_or(iana).replace('_', " "))
}

/// «UTC+1», «UTC+5:30», «UTC−3» of `iana` on `day` (noon), «UTC» when the zone is unknown.
pub fn zone_offset(iana: &str, day: Date) -> String {
    let Ok(tz) = jiff::tz::TimeZone::get(iana) else {
        return "UTC".into();
    };
    let Ok(zoned) = day.at(12, 0, 0, 0).to_zoned_datetime(tz) else {
        return "UTC".into();
    };
    let secs = zoned.offset().seconds();
    let (sign, abs) = if secs < 0 {
        (MINUS, -secs)
    } else {
        ('+', secs)
    };
    let (h, m) = (abs / 3600, abs % 3600 / 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

/// «Берлин, UTC+1 · как на телефоне» / «Berlin, UTC+1 · same as the phone».
pub fn zone_label(z: &Zone, day: Date) -> String {
    let base = format!("{}, {}", zone_city(&z.iana), zone_offset(&z.iana, day));
    if z.follows_phone {
        tf!("{base} · как на телефоне", "{base} · same as the phone")
    } else {
        base
    }
}

/// The Telegram diary linked to this account.
#[derive(Clone, Debug, PartialEq)]
pub struct TelegramLink {
    /// «sasha» (without @).
    pub username: String,
    /// What came over with the link: «412 приёмов перенесено».
    pub meals_moved: u32,
}

/// What the account is and allows (`Me`).
#[derive(Clone, Debug, PartialEq)]
pub struct Me {
    pub is_admin: bool,
    pub telegram: Option<TelegramLink>,
    /// `SetConsent(ai_photos)`: nothing is uploaded without it.
    pub ai_consent: bool,
    /// The fully automatic mode: confident drafts are confirmed after this many hours; 0 = never.
    pub auto_confirm_hours: u32,
    pub zone: Zone,
    /// `Me.targets_set`: a Telegram import brought the targets (S10–S12 are skipped).
    pub targets_set: bool,
}

/// The phone's operating system and the build flavor (`app.info`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Ios,
    Android,
    Desktop,
}

/// Android builds: `auto` scans the library, `play` (Google Play) only takes shared photos (ADR A13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Auto,
    Play,
}

/// Apple Health / Health Connect on this phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthAvail {
    Available,
    /// Android without Health Connect: «Установить Health Connect».
    NeedsInstall,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub os: Os,
    pub flavor: Flavor,
    pub photos: PhotoAccess,
    /// With limited access: how many photos the person opened to the app (S06 «Ты открыл 12 снимков»).
    pub photos_visible: u32,
    /// `photos.status.delete_supported`: the gallery cleanup can run here (iOS, Android 11+ of the `auto` flavor).
    pub photos_delete: bool,
    pub notify: NotifyAccess,
    pub health: HealthAvail,
    /// The phone's own zone (`app.info`), what «как на телефоне» follows.
    pub phone_zone: String,
    /// «Хватит жрать 1.0 (42)».
    pub app_label: String,
    /// `GetServerInfo.privacy_url` (an `https://` page, or `http://` on the home network; "" = none to open).
    pub privacy_url: String,
    /// The server has a Telegram bot, so its import key exists (`GetServerInfo.telegram_bot`; a server older than
    /// ADR-0002 always has one): the onboarding's «Переезд из Telegram», S32's row and S02's key card.
    pub telegram: bool,
}

impl Device {
    /// The Play flavor reads no gallery: S07 instead of S05, no auto-import row in Settings.
    pub fn play(&self) -> bool {
        self.os == Os::Android && self.flavor == Flavor::Play
    }
}

/// What the person has on the server (S34 «Удалится всё…», S32 «4 чека за декабрь»).
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub meals: u32,
    pub photos: u32,
    pub receipts: u32,
    /// Receipts of the current month and its number (1–12).
    pub receipts_month: u32,
    pub month: i8,
}

const MONTHS_NOMINATIVE: [&str; 12] = [
    "январь",
    "февраль",
    "март",
    "апрель",
    "май",
    "июнь",
    "июль",
    "август",
    "сентябрь",
    "октябрь",
    "ноябрь",
    "декабрь",
];

/// «декабрь» / «December».
pub fn month_name(month: i8) -> &'static str {
    // English has no genitive: the date's month is this one.
    current().pick(
        MONTHS_NOMINATIVE[(month.clamp(1, 12) - 1) as usize],
        fmt::month_genitive(month),
    )
}

/// The device settings the screens edit (`hz_core::storage::Settings` and `Profile.weight_from_health`).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// «Искать еду в галерее».
    pub auto_import: bool,
    /// «Удалять фото записанных приёмов из галереи» (`hz_core::photos::cleanup`).
    pub gallery_cleanup: bool,
    /// «Удалено N фото» under it.
    pub gallery_deleted: u64,
    pub reminders: ReminderSettings,
    pub health: HealthSettings,
    pub theme: ThemeChoice,
    /// Settings «Язык / Language» (ADR-0003).
    pub language: hz_core::i18n::LanguageChoice,
}

/// A step of the onboarding, in order (the step dots: 1 of 6 … 6 of 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Consent,
    Telegram,
    Photos,
    Health,
    Notifications,
    Targets,
}

impl Step {
    pub const ORDER: [Step; 6] = [
        Step::Consent,
        Step::Telegram,
        Step::Photos,
        Step::Health,
        Step::Notifications,
        Step::Targets,
    ];
    pub const TOTAL: usize = 6;

    /// 1…6.
    pub fn number(self) -> usize {
        Self::ORDER.iter().position(|s| *s == self).unwrap_or(0) + 1
    }

    /// The screen of the step on this device.
    pub fn route(self, device: &Device) -> Route {
        match self {
            Step::Consent => Route::Consent,
            Step::Telegram => Route::Telegram { code: None },
            Step::Photos if device.play() => Route::PhotosShare,
            Step::Photos => Route::PhotosAuto,
            Step::Health => Route::Health,
            Step::Notifications => Route::NotificationsPrimer,
            Step::Targets => Route::Targets(crate::shell::routes::TargetsStep::About),
        }
    }
}

/// The onboarding (remembered on the device): whether it runs and which steps are behind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Onboarding {
    pub active: bool,
    pub done: Vec<Step>,
}

// ---------------------------------------------------------------- the Telegram key

/// The diary behind a key (`LinkPreview`).
#[derive(Clone, Debug, PartialEq)]
pub struct LinkPreview {
    pub telegram_name: String,
    pub telegram_meals: u32,
    pub telegram_since: Option<Date>,
    /// What this account made in the app before the link and will move (`NEEDS_CONFIRM`).
    pub app_meals: u32,
    pub app_water: u32,
    pub app_activities: u32,
    pub app_receipts: u32,
}

impl LinkPreview {
    /// «Нашёл дневник «Саша»: 412 приёмов пищи с 3 марта, профиль, норма и банк.» / «Found the “Саша” diary:
    /// 412 meals since March 3, the profile, targets and bank.»
    pub fn found(&self, today: Date) -> String {
        let since = self
            .telegram_since
            .map(|d| {
                let d = fmt::date_long(d, today.year());
                tf!(" с {d}", " since {d}")
            })
            .unwrap_or_default();
        let name = &self.telegram_name;
        if self.telegram_meals == 0 {
            return tf!(
                "Нашёл дневник «{name}»: профиль, норма и банк.",
                "Found {name}'s diary: the profile, targets and bank."
            );
        }
        let meals = count(self.telegram_meals as i64, words::MEALS_FOOD);
        tf!(
            "Нашёл дневник «{name}»: {meals}{since}, профиль, норма и банк.",
            "Found {name}'s diary: {meals}{since}, the profile, targets and bank."
        )
    }

    /// «Из приложения туда переедут 3 приёма и 2 записи воды, сделанные до привязки.» / «3 meals and 2 water
    /// entries made in the app before linking move over too.»: None when the account has nothing of its own yet
    /// (zero counts are left out).
    pub fn moving(&self) -> Option<String> {
        // (count, forms, feminine)
        let parts: Vec<(u32, String, bool)> = [
            (
                self.app_meals,
                count(self.app_meals as i64, words::MEALS),
                false,
            ),
            (
                self.app_water,
                {
                    let n = self.app_water as i64;
                    match current() {
                        Locale::Ru => format!("{} воды", count(n, words::ENTRIES)),
                        Locale::En => format!(
                            "{}{NBSP}water {}",
                            fmt::int(n),
                            fmt::plural(n, words::ENTRIES)
                        ),
                    }
                },
                true,
            ),
            (
                self.app_activities,
                count(self.app_activities as i64, words::WORKOUTS),
                true,
            ),
            (
                self.app_receipts,
                count(self.app_receipts as i64, words::RECEIPTS),
                false,
            ),
        ]
        .into_iter()
        .filter(|(n, _, _)| *n > 0)
        .collect();
        let (first, rest) = parts.split_first()?;
        let list = match rest {
            [] => first.1.clone(),
            _ => {
                let mut names: Vec<&str> = parts.iter().map(|p| p.1.as_str()).collect();
                let last = names.pop().unwrap_or_default();
                let names = names.join(", ");
                tf!("{names} и {last}", "{names} and {last}")
            }
        };
        let single = rest.is_empty() && plural_of(first.0 as i64) == Plural::One;
        let (verb, made) = match (single, first.2) {
            (true, false) => ("переедет", "сделанный"),
            (true, true) => ("переедет", "сделанная"),
            (false, _) => ("переедут", "сделанные"),
        };
        Some(tf!(
            "Из приложения туда {verb} {list}, {made} до привязки.",
            "Also moving over: {list} you added in the app before linking."
        ))
    }
}

/// Why a key did not work (`hz-reason`).
#[derive(Clone, Debug, PartialEq)]
pub enum LinkError {
    /// `LINK_CODE_INVALID`.
    Invalid,
    /// `ALREADY_LINKED`.
    AlreadyLinked,
    /// `LIMIT`.
    TooMany,
    /// No answer: the server's message or the network's.
    Other(String),
}

impl LinkError {
    pub fn message(&self) -> String {
        match self {
            LinkError::Invalid => t!(
                "Ключ устарел или уже использован: он живёт 15\u{00A0}минут. Попроси новый — /app в боте.",
                "The key has expired or was already used: it lasts 15\u{00A0}minutes. Ask for a new one with /app in the bot."
            )
            .into(),
            LinkError::AlreadyLinked => t!(
                "Этот Telegram уже привязан к другому аккаунту.",
                "This Telegram account is already linked to another sign-in."
            )
            .into(),
            LinkError::TooMany => t!(
                "Слишком много попыток — подожди минуту.",
                "Too many tries. Wait a minute."
            )
            .into(),
            LinkError::Other(m) => m.clone(),
        }
    }
}

/// S04: the key and what the server said about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum LinkPhase {
    #[default]
    Idle,
    /// The preview is on its way.
    Checking,
    Ready(LinkPreview),
    Failed(LinkError),
    /// «Переношу…».
    Moving(LinkPreview),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    /// Normalised, «7K3M-Q9PX».
    pub code: String,
    pub phase: LinkPhase,
}

// ---------------------------------------------------------------- administrators

/// `Access` of an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Pending,
    Approved,
    Blocked,
}

/// When something happened: a local day and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct When {
    pub day: Date,
    pub at: Clock,
}

impl When {
    /// «вчера, 21:14», «сегодня, 09:12», «вт, 22 дек, 10:05» / «yesterday, 21:14», «Tue, Dec 22, 10:05».
    pub fn label(&self, today: Date) -> String {
        format!("{}, {}", fmt::day_label(self.day, today), self.at.list())
    }
}

/// One person of `ListUsers` (counters only, never meals or photos).
#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub id: i64,
    pub name: String,
    /// «@lena_k» for Telegram users, «dima@…» for app accounts.
    pub handle: String,
    pub access: Access,
    pub is_admin: bool,
    pub is_me: bool,
    /// Has a Keycloak account (the app).
    pub app: bool,
    /// A Telegram user.
    pub telegram: bool,
    pub meals_week: u32,
    pub open_drafts: u32,
    pub created: When,
    pub last_meal: Option<Date>,
}

/// «люди / человек»: «14 людей», «1 человек».
pub const PEOPLE: fmt::Forms = forms(["человек", "человека", "людей"], ["person", "people"]);
/// «8 человек ещё в боте».
pub const PERSONS: fmt::Forms = forms(["человек", "человека", "человек"], ["person", "people"]);
/// «Отправить 14 людям».
pub const PEOPLE_DATIVE: fmt::Forms = forms(["человеку", "людям", "людям"], ["person", "people"]);

impl User {
    /// «приложение + Telegram», «Telegram», «приложение» / «app + Telegram», «Telegram», «app».
    pub fn source(&self) -> &'static str {
        match (self.app, self.telegram) {
            (true, true) => t!("приложение + Telegram", "app + Telegram"),
            (false, true) => "Telegram",
            _ => t!("приложение", "app"),
        }
    }

    /// The line of a pending request: «@lena_k · из Telegram · вчера, 21:14» / «@lena_k · from Telegram · …».
    pub fn request_line(&self, today: Date) -> String {
        let from = if self.telegram && !self.app {
            t!("из Telegram", "from Telegram")
        } else {
            t!("из приложения", "from the app")
        };
        format!("{} · {from} · {}", self.handle, self.created.label(today))
    }

    /// The line in «все»: «приложение + Telegram · 26 приёмов за неделю», «Telegram · 17 за неделю · вчера»,
    /// «приложение · 9 за неделю · 2 черновика ждут», «Telegram · последний раз 3 нед. назад». The first row of the
    /// list names the unit, the others only the number.
    pub fn usage_line(&self, today: Date, first: bool) -> String {
        let mut parts = vec![self.source().to_string()];
        if self.meals_week > 0 {
            let n = if first {
                count(self.meals_week as i64, words::MEALS)
            } else {
                fmt::int(self.meals_week as i64)
            };
            parts.push(tf!("{n} за неделю", "{n} this week"));
            if self.open_drafts > 0 {
                let n = self.open_drafts as i64;
                let verb = if plural_of(n) == Plural::One {
                    "ждёт"
                } else {
                    "ждут"
                };
                let drafts = count(n, words::DRAFTS);
                parts.push(tf!("{drafts} {verb}", "{drafts} waiting"));
            } else if let Some(d) = self.last_meal.filter(|d| *d != today) {
                parts.push(fmt::day_label(d, today));
            }
        } else if let Some(d) = self.last_meal {
            let ago = ago_days(d, today);
            parts.push(tf!("последний раз {ago}", "last seen {ago}"));
        } else {
            parts.push(t!("ещё ничего не записал", "nothing logged yet").into());
        }
        parts.join(" · ")
    }
}

/// «вчера», «5 дн. назад», «3 нед. назад», «2 мес. назад» / «yesterday», «5 days ago», «3 weeks ago», «2 months ago».
pub fn ago_days(d: Date, today: Date) -> String {
    let days = (today - d).get_days().max(0) as i64;
    match days {
        0 => t!("сегодня", "today").into(),
        1 => t!("вчера", "yesterday").into(),
        2..=6 => tf!("{days}{NBSP}дн. назад", "{days}{NBSP}days ago"),
        7..=30 => {
            let w = days / 7;
            let wk = if w == 1 { "week" } else { "weeks" };
            tf!("{w}{NBSP}нед. назад", "{w}{NBSP}{wk} ago")
        }
        _ => {
            let m = days / 30;
            let mo = if m == 1 { "month" } else { "months" };
            tf!("{m}{NBSP}мес. назад", "{m}{NBSP}{mo} ago")
        }
    }
}

/// `GetSystemStatus`, as S35's card says it.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemStatus {
    pub storage_up: bool,
    pub storage_error: Option<String>,
    /// «Claude», «Token Factory».
    pub llm: String,
    pub queued: u32,
    pub processing: u32,
}

impl SystemStatus {
    /// Healthy: the card's icon is `good`, otherwise its failures are in `bad_ink`.
    pub fn ok(&self) -> bool {
        self.storage_up
    }

    /// «Сервер в порядке · ИИ: Claude · очередь: 1 черновик · фото: хранилище доступно» / «Server OK · AI: Claude ·
    /// queue: 1 draft · photos: storage up».
    pub fn line(&self) -> String {
        let n = (self.queued + self.processing) as i64;
        let queue = if n == 0 {
            t!("очередь пуста", "queue empty").to_string()
        } else {
            let drafts = count(n, words::DRAFTS);
            tf!("очередь: {drafts}", "queue: {drafts}")
        };
        let photos = if self.storage_up {
            t!("фото: хранилище доступно", "photos: storage up").to_string()
        } else {
            let why = self
                .storage_error
                .as_deref()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default();
            tf!(
                "фото: хранилище недоступно{why}",
                "photos: storage down{why}"
            )
        };
        let head = if self.ok() {
            t!("Сервер в порядке", "Server OK")
        } else {
            t!("Сервер с ошибками", "Server has errors")
        };
        let llm = &self.llm;
        tf!(
            "{head} · ИИ: {llm} · {queue} · {photos}",
            "{head} · AI: {llm} · {queue} · {photos}"
        )
    }
}

/// What administrators see: the people, the server, the announcement being written.
#[derive(Clone, Debug, PartialEq)]
pub struct Admin {
    pub users: Vec<User>,
    pub system: SystemStatus,
    /// The announcement draft (kept while the person moves between screens).
    pub draft: String,
    /// «И в Telegram».
    pub telegram: bool,
}

impl Admin {
    pub fn total(&self) -> usize {
        self.users.len()
    }

    pub fn pending(&self) -> Vec<&User> {
        self.users
            .iter()
            .filter(|u| u.access == Access::Pending)
            .collect()
    }

    /// Active this week: at least one meal in the last 7 days.
    pub fn active_week(&self) -> usize {
        self.users.iter().filter(|u| u.meals_week > 0).count()
    }

    /// Everyone who is not waiting: you first, then in the order they came (stable: it does not jump with activity).
    pub fn others(&self) -> Vec<&User> {
        let mut v: Vec<&User> = self
            .users
            .iter()
            .filter(|u| u.access != Access::Pending)
            .collect();
        v.sort_by(|a, b| {
            b.is_me
                .cmp(&a.is_me)
                .then((a.created.day, a.created.at).cmp(&(b.created.day, b.created.at)))
                .then(a.name.cmp(&b.name))
        });
        v
    }

    /// Telegram users who still use the bot (they get the announcement in Telegram too).
    pub fn in_bot(&self) -> usize {
        self.users
            .iter()
            .filter(|u| u.telegram && u.access == Access::Approved && !u.is_me)
            .count()
    }

    /// Who reads the announcement in the app (`ListAnnouncements`): every account, as «Отправить 14 людям» counts.
    pub fn recipients(&self) -> usize {
        self.users.len()
    }
}

// ---------------------------------------------------------------- invites of a server in local mode

/// An open invite (`AdminService.ListInvites`): who it is for and until when.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub id: i64,
    /// «Мама»; "" = no name given.
    pub name: String,
    /// It makes an administrator.
    pub admin: bool,
    /// The local day it expires.
    pub expires: Date,
    /// A new login into an account that exists (`for_user_id`: a second phone, back after a sign-out), not a new
    /// account.
    pub second_device: bool,
}

impl Invite {
    /// «Мама», «Без имени» / «No name».
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            t!("Без имени", "No name").into()
        } else {
            self.name.trim().to_string()
        }
    }

    /// «до 2 января · админ», «до 2 января 2027 · новый вход» / «until January 2 · admin · new sign-in».
    pub fn line(&self, today: Date) -> String {
        let until = fmt::date_long(self.expires, today.year());
        let mut parts = vec![tf!("до {until}", "until {until}")];
        if self.admin {
            parts.push(t!("админ", "admin").into());
        }
        if self.second_device {
            parts.push(t!("новый вход", "new sign-in").into());
        }
        parts.join(" · ")
    }
}

/// The invite just made: its code is shown once (the server keeps only its hash).
#[derive(Clone, Debug, PartialEq)]
pub struct CreatedInvite {
    pub invite: Invite,
    pub code: String,
    /// `https://<server>/join#code=…`.
    pub join_url: String,
}

impl CreatedInvite {
    /// What «Поделиться ссылкой» sends: the link, and the code for when the link does not open the app.
    pub fn share_text(&self, server: &str, today: Date) -> String {
        let what = if self.invite.second_device {
            tf!(
                "Вход в твой аккаунт на «{server}»",
                "Sign-in to your account on “{server}”"
            )
        } else {
            tf!("Приглашение в «{server}»", "An invite to “{server}”")
        };
        let (url, code, until) = (
            &self.join_url,
            &self.code,
            fmt::date_long(self.invite.expires, today.year()),
        );
        tf!(
            "{what}: {url}\nКод: {code} — действует до {until}, один раз.",
            "{what}: {url}\nCode: {code}, valid once, until {until}."
        )
    }
}

/// Whom an invite lets in. A new login into someone else's account is not the app's to make: it would open their
/// diary to the administrator, who sees counters only — the server refuses it (PERMISSION_DENIED), its operator
/// makes those (`foodbot invite --for-user`).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum InviteFor {
    /// A new person: a new account (`for_user_id` 0).
    #[default]
    New,
    /// A new login into the administrator's own account (`for_user_id` = their user id, the session's): a second
    /// phone, or the way back after a sign-out — the same diary and rights.
    Me,
}

impl InviteFor {
    /// A login into an account that exists.
    pub fn existing(&self) -> bool {
        !matches!(self, InviteFor::New)
    }
}

/// «Пригласить»: the name and whether the invite makes an administrator; «Новый вход»: whose account it opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InviteForm {
    pub name: String,
    pub admin: bool,
    pub whom: InviteFor,
}

/// A dialog of S32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsDialog {
    /// «Выйти?».
    Logout,
    /// «Сменить сервер?».
    ChangeServer,
}

/// Time of day in settings and sentences: «9:00», «21:30» (no leading zero).
pub fn clock(t: ClockTime) -> String {
    format!("{}:{:02}", t.hour(), t.minute())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with_locale;
    use jiff::civil::date;

    const TODAY: Date = date(2026, 12, 26);

    #[test]
    fn the_first_step_says_what_is_wrong_in_ty() {
        with_locale(Locale::Ru, || {
            let e = validate_about(&Profile::default());
            assert_eq!(e.sex, Some(err_sex()));
            assert_eq!(e.age, Some(err_age()));
            assert_eq!(e.height, Some(err_height()));
            assert_eq!(e.weight, Some(err_weight()));
            let mut p = Profile {
                sex: Some(Sex::Female),
                age: Some(9),
                height_cm: Some(99),
                weight_kg: Some(301.0),
                ..Profile::default()
            };
            let e = validate_about(&p);
            assert_eq!(
                (e.sex, e.age, e.height, e.weight),
                (
                    None,
                    Some(err_age()),
                    Some(err_height()),
                    Some(err_weight())
                )
            );
            p.age = Some(100);
            p.height_cm = Some(250);
            p.weight_kg = Some(30.0);
            assert!(!validate_about(&p).any());
            assert_eq!(parse_int(" 41 "), Some(41));
            assert_eq!(parse_int("4a"), None);
            assert_eq!(parse_decimal("84,5"), Some(84.5));
            assert_eq!(parse_decimal("84.5"), Some(84.5));
            assert_eq!(parse_decimal(""), None);
            assert!(derive(&Profile::default()).is_none());
        });
    }

    #[test]
    fn goals_and_activities_read_as_in_the_bot() {
        with_locale(Locale::Ru, || {
            let chips: Vec<String> = Goal::ALL.iter().map(|g| g.chip()).collect();
            assert_eq!(
                chips,
                vec![
                    "Похудеть мягко \u{2212}10\u{00A0}%",
                    "Похудеть \u{2212}15\u{00A0}%",
                    "Похудеть быстро \u{2212}25\u{00A0}%",
                    "Держать вес",
                    "Набрать +10\u{00A0}%",
                ]
            );
            assert_eq!(Goal::Lose.short(), "похудеть \u{2212}15\u{00A0}%");
            assert_eq!(factor_text(1.725), "×1,725");
            assert_eq!(factor_text(1.2), "×1,2");
            assert_eq!(&*activity_of(1.4).word, "Лёгкий");
            assert_eq!(&*activity_of(1.55).word, "Средний");
            assert_eq!(&*activity_of(1.9).word, "Очень высокий");
            assert_eq!(signed_percent(-15), "\u{2212}15\u{00A0}%");
            assert_eq!(signed_percent(10), "+10\u{00A0}%");
        });
    }

    #[test]
    fn the_bots_floors_of_fiber_and_water() {
        with_locale(Locale::Ru, || {
            assert_eq!(fiber_goal(2100), 29);
            assert_eq!(fiber_goal(1500), 25);
            assert_eq!(fiber_goal(0), 25);
            assert_eq!(water_goal(84.0), 2700);
            assert_eq!(water_goal(40.0), 1500);
            assert_eq!(water_goal(0.0), 2000);
        });
    }

    #[test]
    fn what_a_link_moves_agrees_in_number_and_gender() {
        with_locale(Locale::Ru, || {
            let base = LinkPreview {
                telegram_name: "Саша".into(),
                telegram_meals: 412,
                telegram_since: Some(date(2025, 3, 3)),
                app_meals: 0,
                app_water: 1,
                app_activities: 0,
                app_receipts: 0,
            };
            assert_eq!(
                base.found(TODAY),
                "Нашёл дневник «Саша»: 412\u{00A0}приёмов пищи с 3\u{00A0}марта 2025, профиль, норма и банк."
            );
            assert_eq!(
                base.moving().unwrap(),
                "Из приложения туда переедет 1\u{00A0}запись воды, сделанная до привязки."
            );
            let one_meal = LinkPreview {
                app_meals: 21,
                app_water: 0,
                ..base.clone()
            };
            assert_eq!(
                one_meal.moving().unwrap(),
                "Из приложения туда переедет 21\u{00A0}приём, сделанный до привязки."
            );
            let several = LinkPreview {
                app_meals: 1,
                app_water: 0,
                app_activities: 2,
                app_receipts: 5,
                ..base.clone()
            };
            assert_eq!(
                several.moving().unwrap(),
                "Из приложения туда переедут 1\u{00A0}приём, 2\u{00A0}тренировки и 5\u{00A0}чеков, сделанные до привязки."
            );
            let none = LinkPreview {
                app_water: 0,
                ..base
            };
            assert_eq!(none.moving(), None);
            assert!(LinkError::Invalid.message().starts_with("Ключ устарел"));
            assert_eq!(
                LinkError::AlreadyLinked.message(),
                "Этот Telegram уже привязан к другому аккаунту."
            );
        });
    }

    #[test]
    fn zones_read_as_cities_with_their_offset() {
        with_locale(Locale::Ru, || {
            let z = Zone {
                iana: "Europe/Berlin".into(),
                follows_phone: true,
            };
            assert_eq!(zone_label(&z, TODAY), "Берлин, UTC+1 · как на телефоне");
            assert_eq!(zone_offset("Europe/Moscow", TODAY), "UTC+3");
            assert_eq!(zone_offset("Europe/London", TODAY), "UTC+0");
            assert_eq!(zone_offset("America/New_York", TODAY), "UTC\u{2212}5");
            assert_eq!(zone_offset("Asia/Kolkata", TODAY), "UTC+5:30");
            assert_eq!(zone_city("America/New_York"), "New York");
        });
    }

    #[test]
    fn invites_read_as_who_and_until_when() {
        with_locale(Locale::Ru, || {
            let i = Invite {
                id: 3,
                name: "Мама".into(),
                admin: false,
                expires: date(2027, 1, 2),
                second_device: false,
            };
            assert_eq!(i.title(), "Мама");
            assert_eq!(i.line(TODAY), "до 2\u{00A0}января 2027");
            let a = Invite {
                name: " ".into(),
                admin: true,
                second_device: true,
                expires: date(2026, 12, 30),
                ..i.clone()
            };
            assert_eq!(a.title(), "Без имени");
            assert_eq!(a.line(TODAY), "до 30\u{00A0}декабря · админ · новый вход");
            let c = CreatedInvite {
                invite: i,
                code: "K7QM-3XPV-9DNA".into(),
                join_url: "https://hvatit.example.org/join#code=K7QM-3XPV-9DNA".into(),
            };
            let t = c.share_text("Семейный дневник", TODAY);
            assert!(t.starts_with(
                "Приглашение в «Семейный дневник»: https://hvatit.example.org/join#code="
            ));
            assert!(
                t.contains("Код: K7QM-3XPV-9DNA — действует до 2\u{00A0}января 2027, один раз.")
            );
            // A new login into an account: said as such.
            let again = CreatedInvite {
                invite: Invite {
                    second_device: true,
                    ..c.invite.clone()
                },
                ..c
            };
            assert!(
                again
                    .share_text("Семейный дневник", TODAY)
                    .starts_with("Вход в твой аккаунт на «Семейный дневник»: https://")
            );
            assert!(InviteFor::Me.existing() && !InviteFor::New.existing());
        });
    }

    #[test]
    fn small_words() {
        with_locale(Locale::Ru, || {
            assert_eq!(month_name(12), "декабрь");
            assert_eq!(clock(ClockTime::new(9, 0)), "9:00");
            assert_eq!(clock(ClockTime::new(21, 30)), "21:30");
            assert_eq!(ago_days(date(2026, 12, 19), TODAY), "1\u{00A0}нед. назад");
            assert_eq!(ago_days(date(2026, 12, 25), TODAY), "вчера");
            assert_eq!(ago_days(date(2026, 12, 23), TODAY), "3\u{00A0}дн. назад");
            assert_eq!(
                When {
                    day: date(2026, 12, 22),
                    at: Clock::hm(10, 5)
                }
                .label(TODAY),
                "вт, 22\u{00A0}дек, 10:05"
            );
        });
    }

    #[test]
    fn the_account_lines_read_in_english() {
        with_locale(Locale::En, || {
            let chips: Vec<String> = Goal::ALL.iter().map(|g| g.chip()).collect();
            assert_eq!(
                chips,
                vec![
                    "Lose slowly \u{2212}10%",
                    "Lose weight \u{2212}15%",
                    "Lose fast \u{2212}25%",
                    "Maintain",
                    "Gain +10%",
                ]
            );
            assert_eq!(factor_text(1.725), "×1.725");
            assert_eq!(&*activity_of(1.4).word, "Light");
            assert_eq!(
                activity_of(1.4).example.to_string(),
                "walks, 1–2\u{00A0}workouts a week"
            );
            assert_eq!(Sex::Female.label(), "Female");
            let p = Profile {
                sex: Some(Sex::Male),
                age: Some(41),
                height_cm: Some(180),
                weight_kg: Some(84.0),
                pal: 1.4,
                goal: Some(Goal::Lose),
                weight_from_health: false,
            };
            assert_eq!(
                p.line(),
                "180\u{00A0}cm · 84\u{00A0}kg · 41\u{00A0}years · lose weight \u{2212}15%"
            );
            let d = derive(&p).unwrap();
            assert!(d.bmr_line().starts_with("BMR 1,"), "{}", d.bmr_line());
            assert!(d.bmr_line().contains("× 1.4 (light) = burn "));
            assert!(
                d.goal_line().0.starts_with("Burn ")
                    && d.goal_line().0.contains("15% (lose weight) = ")
            );
            assert_eq!(d.water_note(), "33\u{00A0}ml per kg");
            assert_eq!(err_age(), "Age: from 10 to 100\u{00A0}years.");
            let z = Zone {
                iana: "Europe/Moscow".into(),
                follows_phone: true,
            };
            assert_eq!(zone_label(&z, TODAY), "Moscow, UTC+3 · same as the phone");
            let link = LinkPreview {
                telegram_name: "Sasha".into(),
                telegram_meals: 412,
                telegram_since: Some(date(2025, 3, 3)),
                app_meals: 1,
                app_water: 2,
                app_activities: 0,
                app_receipts: 0,
            };
            assert_eq!(
                link.found(TODAY),
                "Found Sasha's diary: 412\u{00A0}meals since March\u{00A0}3, 2025, the profile, targets and bank."
            );
            assert_eq!(
                link.moving().unwrap(),
                "Also moving over: 1\u{00A0}meal and 2\u{00A0}water entries you added in the app before linking."
            );
            assert_eq!(
                LinkError::TooMany.message(),
                "Too many tries. Wait a minute."
            );
            assert_eq!(ago_days(date(2026, 12, 19), TODAY), "1\u{00A0}week ago");
            assert_eq!(month_name(12), "December");
            let i = Invite {
                id: 3,
                name: String::new(),
                admin: true,
                expires: date(2027, 1, 2),
                second_device: true,
            };
            assert_eq!(i.title(), "No name");
            assert_eq!(
                i.line(TODAY),
                "until January\u{00A0}2, 2027 · admin · new sign-in"
            );
            let status = SystemStatus {
                storage_up: false,
                storage_error: Some("timeout".into()),
                llm: "Claude".into(),
                queued: 1,
                processing: 0,
            };
            assert_eq!(
                status.line(),
                "Server has errors · AI: Claude · queue: 1\u{00A0}draft · photos: storage down (timeout)"
            );
        });
    }
}
