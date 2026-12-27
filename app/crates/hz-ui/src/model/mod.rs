//! View-models: plain structs the screens render from, independent of the API types. The wiring step maps
//! `hz_core::pb` messages onto them; until then [`crate::mock`] fills them with the numbers of the design's mock
//! (DESIGN.md §10). The display rules that DESIGN.md fixes (inbox order, «Подтвердить все», plate states, macro
//! lights) live next to the structs, with tests.

pub mod charts;
pub mod day;
pub mod draft;

pub use crate::components::chips::Confidence;

/// `MealType`: from the first photo's local hour, or what the person said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MealType {
    Breakfast,
    Lunch,
    Dinner,
    Snack,
}

impl MealType {
    /// «завтрак», «обед», «ужин», «перекус» (lower case: datelines and sentences).
    pub fn word(self) -> &'static str {
        match self {
            MealType::Breakfast => "завтрак",
            MealType::Lunch => "обед",
            MealType::Dinner => "ужин",
            MealType::Snack => "перекус",
        }
    }

    /// The meal of a local hour, as the server's `MealTypeFor`: 05–11 breakfast, 11–16 lunch, 16–22 dinner,
    /// otherwise a snack (for local items that have no draft yet).
    pub fn of_hour(h: u16) -> Self {
        match h {
            5..=10 => MealType::Breakfast,
            11..=15 => MealType::Lunch,
            16..=21 => MealType::Dinner,
            _ => MealType::Snack,
        }
    }
}

/// Protein, fat, carbs, fiber in grams.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Macros {
    pub protein: f64,
    pub fat: f64,
    pub carbs: f64,
    pub fiber: f64,
}

impl Macros {
    pub const fn new(protein: f64, fat: f64, carbs: f64, fiber: f64) -> Self {
        Self {
            protein,
            fat,
            carbs,
            fiber,
        }
    }

    /// «Б 30 · Ж 24 · У 52 · Кл 10».
    pub fn line(&self) -> String {
        crate::fmt::macro_line(self.protein, self.fat, self.carbs, self.fiber)
    }
}

impl std::ops::Add for Macros {
    type Output = Macros;
    fn add(self, o: Macros) -> Macros {
        Macros::new(
            self.protein + o.protein,
            self.fat + o.fat,
            self.carbs + o.carbs,
            self.fiber + o.fiber,
        )
    }
}

/// A status colour that always comes with a word: within target, attention, over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Good,
    Warn,
    Bad,
}

/// The grammatical gender (or number) of a workout's name, which the past tense agrees with: «прогулка вернула»,
/// «бег погасил», «плавание вернуло», «танцы вернули».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gender {
    Feminine,
    Masculine,
    Neuter,
    Plural,
}

impl Gender {
    /// The gender of the first word of `subject` («Прогулка 25 мин», «велосипед», «Быстрая ходьба 30 мин»): the
    /// names of the activity kinds and their credit words by a table, any other word (a workout type the server
    /// names) by its ending.
    pub fn of(subject: &str) -> Self {
        let word = subject
            .split(|c: char| !c.is_alphabetic() && c != '-')
            .find(|w| !w.is_empty())
            .unwrap_or("")
            .to_lowercase();
        match word.as_str() {
            "прогулка"
            | "пробежка"
            | "ходьба"
            | "быстрая"
            | "лестница"
            | "тренировка"
            | "силовая"
            | "йога" => Gender::Feminine,
            "бег" | "велосипед" | "эллипс" | "теннис" | "футбол" => {
                Gender::Masculine
            }
            "плавание" | "движение" | "катание" => Gender::Neuter,
            "танцы" | "лыжи" | "коньки" => Gender::Plural,
            w => match w.chars().last() {
                Some('а' | 'я') => Gender::Feminine,
                Some('о' | 'е' | 'ё') => Gender::Neuter,
                Some('ы' | 'и') => Gender::Plural,
                _ => Gender::Masculine,
            },
        }
    }

    /// The past tense of a verb given in its masculine form: «вернул» → «вернула», «вернуло», «вернули».
    pub fn past(self, masculine: &str) -> String {
        let ending = match self {
            Gender::Masculine => "",
            Gender::Feminine => "а",
            Gender::Neuter => "о",
            Gender::Plural => "и",
        };
        format!("{masculine}{ending}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_agree_with_their_workout() {
        assert_eq!(
            Gender::of("Прогулка 25\u{00A0}мин").past("погасил"),
            "погасила"
        );
        assert_eq!(Gender::of("Бег 30\u{00A0}мин").past("погасил"), "погасил");
        assert_eq!(Gender::of("велосипед").past("вернул"), "вернул");
        assert_eq!(Gender::of("плавание").past("вернул"), "вернуло");
        assert_eq!(
            Gender::of("Быстрая ходьба 40\u{00A0}мин").past("вернул"),
            "вернула"
        );
        assert_eq!(
            Gender::of("Танцы 45\u{00A0}мин").past("погасил"),
            "погасили"
        );
        assert_eq!(Gender::of("Гребля 20\u{00A0}мин"), Gender::Feminine);
        assert_eq!(Gender::of("Бокс"), Gender::Masculine);
    }
}
