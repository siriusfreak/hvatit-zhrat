//! The two languages of the app (docs/app/ADR-0003-i18n.md): Russian, the reference, and US English.
//!
//! Every text a person reads is written once, with both languages side by side in the same source:
//!
//! ```
//! use hz_core::{t, tf};
//! let n = 3;
//! let title: &'static str = t!("Нашлось", "Found");
//! let line: String = tf!("Осталось {n}", "{n} left");
//! ```
//!
//! [`t!`] picks one of two `&'static str` by the [current] locale; [`tf!`] is `format!` with one template per
//! language (both are checked by the compiler: an argument named in one template and not in the other, a missing
//! language, a typo in `{n}` — all are build errors). Words that agree with a count are [`crate::format::Forms`]
//! (Russian one/few/many, English one/other); numbers, dates and weekdays come from [`crate::format`], which
//! follows the same locale.
//!
//! The locale is process-wide ([`set_current`]): the UI sets it from the person's choice (Settings «Язык /
//! Language») or the device's languages ([`Locale::from_languages`]); a background run sets it from the stored
//! setting before it writes a notification. Tests pin it for their own thread with [`with_locale`], so tests in
//! both languages run in parallel.

/// One of two `&'static str` by the current locale: `t!("Сохранить", "Save")`.
#[macro_export]
macro_rules! t {
    ($ru:expr, $en:expr $(,)?) => {
        match $crate::i18n::current() {
            $crate::i18n::Locale::Ru => $ru,
            $crate::i18n::Locale::En => $en,
        }
    };
}

/// `format!` with a template per language: `tf!("{n} из {m}", "{n} of {m}")`, `tf!("Осталось {}", "{} left", x)`.
/// Both templates are checked against the same arguments; prefer inline names (`{n}`), which either template
/// may leave out.
#[macro_export]
macro_rules! tf {
    ($ru:literal, $en:literal $(, $($arg:tt)*)?) => {
        match $crate::i18n::current() {
            $crate::i18n::Locale::Ru => ::std::format!($ru $(, $($arg)*)?),
            $crate::i18n::Locale::En => ::std::format!($en $(, $($arg)*)?),
        }
    };
}

use std::{
    cell::Cell,
    sync::atomic::{AtomicU8, Ordering},
};

use serde::{Deserialize, Serialize};

/// A language of the interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    /// Russian: the reference, every text is written in it first.
    #[default]
    Ru,
    /// US English, metric units.
    En,
}

impl Locale {
    pub const ALL: [Locale; 2] = [Locale::Ru, Locale::En];

    /// `ru` / `en`: the `hz-locale` metadata of every call and `UpdateMe.locale`.
    pub const fn code(self) -> &'static str {
        match self {
            Locale::Ru => "ru",
            Locale::En => "en",
        }
    }

    /// The language of a BCP 47 / POSIX tag: `ru`, `ru-RU`, `ru_RU.UTF-8` → Russian, anything else → English.
    pub fn from_tag(tag: &str) -> Locale {
        let lang = tag
            .trim()
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if lang == "ru" { Locale::Ru } else { Locale::En }
    }

    /// The device's preferred languages, most wanted first: the first one decides (ru* → Russian, anything
    /// else → English); no language at all → Russian, the reference.
    pub fn from_languages<S: AsRef<str>>(tags: &[S]) -> Locale {
        tags.iter()
            .map(|t| t.as_ref().trim())
            .find(|t| !t.is_empty() && *t != "C" && *t != "POSIX")
            .map(Locale::from_tag)
            .unwrap_or(Locale::Ru)
    }

    /// One of two values of this locale.
    #[inline]
    pub fn pick<T>(self, ru: T, en: T) -> T {
        match self {
            Locale::Ru => ru,
            Locale::En => en,
        }
    }

    /// The name of the language in itself (the choice in Settings).
    pub const fn native_name(self) -> &'static str {
        match self {
            Locale::Ru => "Русский",
            Locale::En => "English",
        }
    }
}

/// What the person chose in Settings «Язык / Language» (`storage::Settings.language`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageChoice {
    /// The device's language.
    #[default]
    System,
    Ru,
    En,
}

impl LanguageChoice {
    pub const ALL: [LanguageChoice; 3] = [
        LanguageChoice::System,
        LanguageChoice::Ru,
        LanguageChoice::En,
    ];

    /// The locale of this choice on a device whose languages resolve to `system`.
    pub fn resolve(self, system: Locale) -> Locale {
        match self {
            LanguageChoice::System => system,
            LanguageChoice::Ru => Locale::Ru,
            LanguageChoice::En => Locale::En,
        }
    }

    /// The option's label: «Как в системе» / «System» in the current language, the languages in themselves.
    pub fn label(self) -> &'static str {
        match self {
            LanguageChoice::System => t!("Как в системе", "System"),
            LanguageChoice::Ru => Locale::Ru.native_name(),
            LanguageChoice::En => Locale::En.native_name(),
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static PINNED: Cell<Option<Locale>> = const { Cell::new(None) };
}

fn to_u8(l: Locale) -> u8 {
    match l {
        Locale::Ru => 0,
        Locale::En => 1,
    }
}

/// The locale texts are written in now: this thread's pin ([`with_locale`]) or the process's ([`set_current`]).
#[inline]
pub fn current() -> Locale {
    if let Some(l) = PINNED.with(Cell::get) {
        return l;
    }
    match CURRENT.load(Ordering::Relaxed) {
        1 => Locale::En,
        _ => Locale::Ru,
    }
}

/// Sets the process's locale (the UI's choice, a background run's stored setting). Returns whether it changed.
pub fn set_current(l: Locale) -> bool {
    CURRENT.swap(to_u8(l), Ordering::Relaxed) != to_u8(l)
}

/// Runs `f` with this thread's texts in `l` (tests, the gallery's pages), then restores what was pinned before.
pub fn with_locale<R>(l: Locale, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Locale>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PINNED.with(|p| p.set(self.0));
        }
    }
    let _restore = Restore(PINNED.with(|p| p.replace(Some(l))));
    f()
}

/// The app's name (ADR-0003 §«The name»): «Хватит жрать» in Russian, «Stop Overeating» in English. Running text,
/// titles, notifications and the window's title use it; the wordmark does not ([`WORDMARK`]).
pub fn app_name() -> &'static str {
    t!("Хватит жрать", "Stop Overeating")
}

/// The brand as the design draws it (DISPLAY on the login board): Russian in both languages. In English the
/// screen shows [`wordmark_gloss`] under it.
pub const WORDMARK: &str = "Хватит жрать";

/// The English gloss under the Russian wordmark; None in Russian.
pub fn wordmark_gloss() -> Option<&'static str> {
    match current() {
        Locale::Ru => None,
        Locale::En => Some("Stop Overeating"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_resolve_to_a_language() {
        assert_eq!(Locale::from_tag("ru"), Locale::Ru);
        assert_eq!(Locale::from_tag("ru-RU"), Locale::Ru);
        assert_eq!(Locale::from_tag("ru_UA.UTF-8"), Locale::Ru);
        assert_eq!(Locale::from_tag("RU"), Locale::Ru);
        assert_eq!(Locale::from_tag("en-US"), Locale::En);
        assert_eq!(Locale::from_tag("de_DE"), Locale::En);
        assert_eq!(Locale::from_tag("uk"), Locale::En);
        assert_eq!(Locale::from_languages(&["de-DE", "ru-RU"]), Locale::En);
        assert_eq!(Locale::from_languages(&["", "C", "ru-RU"]), Locale::Ru);
        assert_eq!(Locale::from_languages::<&str>(&[]), Locale::Ru);
    }

    #[test]
    fn choices_override_the_system() {
        assert_eq!(LanguageChoice::System.resolve(Locale::En), Locale::En);
        assert_eq!(LanguageChoice::Ru.resolve(Locale::En), Locale::Ru);
        assert_eq!(LanguageChoice::En.resolve(Locale::Ru), Locale::En);
    }

    #[test]
    fn a_pin_is_per_thread_and_restored() {
        with_locale(Locale::En, || {
            assert_eq!(t!("Сохранить", "Save"), "Save");
            let n = 3;
            assert_eq!(tf!("{n} из {}", "{n} of {}", 5), "3 of 5");
            with_locale(Locale::Ru, || assert_eq!(app_name(), "Хватит жрать"));
            assert_eq!(app_name(), "Stop Overeating");
            assert_eq!(wordmark_gloss(), Some("Stop Overeating"));
            assert_eq!(LanguageChoice::System.label(), "System");
        });
        with_locale(Locale::Ru, || {
            assert_eq!(t!("Сохранить", "Save"), "Сохранить");
            assert_eq!(LanguageChoice::System.label(), "Как в системе");
            assert_eq!(LanguageChoice::En.label(), "English");
        });
    }
}
