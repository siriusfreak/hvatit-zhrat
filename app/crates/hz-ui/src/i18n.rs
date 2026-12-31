//! The interface's language in gpui (docs/app/ADR-0003-i18n.md): the person's choice (Settings «Язык / Language»)
//! over the device's languages, kept as a gpui global next to the process-wide locale of [`hz_core::i18n`].
//!
//! Strings are written with `t!` / `tf!` (hz-core's macros, in scope in the whole crate) right where they are
//! drawn; numbers, dates and plurals go through [`crate::fmt`]. A change of language sets the locale and re-renders
//! every window; the live backend then asks the server again itself (`LiveApp::relocalize`), so the texts the
//! view-models were built with follow too.

use gpui::{App, Global};
pub use hz_core::i18n::{
    LanguageChoice, Locale, WORDMARK, app_name, current, with_locale, wordmark_gloss,
};

/// The person's choice and what the device asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Language {
    pub choice: LanguageChoice,
    pub system: Locale,
}

impl Language {
    pub fn locale(&self) -> Locale {
        self.choice.resolve(self.system)
    }
}

impl Global for Language {}

pub fn language(cx: &App) -> Language {
    cx.try_global::<Language>().copied().unwrap_or(Language {
        choice: LanguageChoice::System,
        system: current(),
    })
}

/// The locale in effect.
pub fn locale(cx: &App) -> Locale {
    language(cx).locale()
}

/// Settings «Язык / Language»: applies at once (every window re-renders in the new language).
pub fn set_language(choice: LanguageChoice, cx: &mut App) {
    let mut l = language(cx);
    l.choice = choice;
    apply(l, cx);
}

/// The device's languages resolved to `system` (start-up, a change of the system language).
pub fn follow_system(system: Locale, cx: &mut App) {
    let mut l = language(cx);
    l.system = system;
    apply(l, cx);
}

/// Both at once (the live app's start: the stored choice and the device's languages).
pub fn init_language(choice: LanguageChoice, system: Locale, cx: &mut App) {
    apply(Language { choice, system }, cx);
}

fn apply(l: Language, cx: &mut App) {
    let before = cx.try_global::<Language>().map(Language::locale);
    cx.set_global(l);
    let locale = l.locale();
    let changed = hz_core::i18n::set_current(locale) || before.is_some_and(|b| b != locale);
    if changed {
        // The desktop window's title is the app's name in the language of the moment.
        for w in cx.windows() {
            let _ = w.update(cx, |_, window, _| window.set_window_title(app_name()));
        }
    }
    cx.refresh_windows();
}

/// The labels of Settings «Язык / Language» (System / Русский / English), in that order.
pub fn choice_labels() -> [&'static str; 3] {
    LanguageChoice::ALL.map(LanguageChoice::label)
}

/// The row's title: both languages, so a person who cannot read the current one still finds it.
pub const ROW_TITLE: &str = "Язык / Language";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_reads_in_both_languages() {
        with_locale(Locale::En, || {
            assert_eq!(choice_labels(), ["System", "Русский", "English"]);
        });
        with_locale(Locale::Ru, || {
            assert_eq!(choice_labels(), ["Как в системе", "Русский", "English"]);
        });
        assert!(ROW_TITLE.contains("Язык") && ROW_TITLE.contains("Language"));
        let l = Language {
            choice: LanguageChoice::System,
            system: Locale::En,
        };
        assert_eq!(l.locale(), Locale::En);
    }

    #[test]
    fn the_shared_ui_speaks_english() {
        use crate::{
            model::{MealType, draft::ConfirmAll},
            shell::routes::{Route, Tab},
        };
        with_locale(Locale::En, || {
            assert_eq!(Tab::Inbox.label(), "Found");
            assert_eq!(Route::Settings.title(), "Settings");
            assert_eq!(MealType::Lunch.word(), "lunch");
            let all = ConfirmAll {
                items: vec![(1, 1, None), (2, 1, None)],
                kcal: 1983,
                approximate: true,
            };
            assert_eq!(all.label(), "Log all · 2 · ≈\u{00A0}1,983\u{00A0}kcal");
            assert_eq!(crate::fmt::of(1067, 1972), "1,067 of 1,972");
        });
        with_locale(Locale::Ru, || {
            assert_eq!(Tab::Inbox.label(), "Нашлось");
            assert_eq!(MealType::Lunch.word(), "обед");
        });
    }
}
