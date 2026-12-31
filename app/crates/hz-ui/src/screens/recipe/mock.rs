//! The design's «Что приготовить» at 13:40 on its Saturday: 905 ккал left (Б 85 · Ж 17 · У 139), a week of
//! receipts, and the answers the mock server gives (in the format of `agent.recipeInstruction` as
//! `views.PlainText` turns it into text).

use std::time::Duration;

use gpui::App;

use super::model::{RecipeContext, Thread, Turn};
use crate::{
    shell::routes::ScreenId,
    stores::{Intent, Stores, WeakStores},
};

/// What the person has at home in the gallery's thread.
pub fn pantry() -> &'static str {
    t!("творог, яйца, кабачок", "cottage cheese, eggs, a zucchini")
}

/// The remainder of the mock day and its purchases.
pub fn context() -> RecipeContext {
    RecipeContext {
        targets_set: true,
        kcal: 905,
        protein: 85,
        fat: 17,
        carbs: 139,
        fiber: 17,
        purchases: [
            t!("Творог 5%", "Cottage cheese 5%"),
            t!("Яйца", "Eggs"),
            t!("Хлеб бородинский", "Rye bread"),
            t!("Индейка копчёная", "Smoked turkey"),
            t!("Кабачок", "Zucchini"),
            t!("Помидоры черри", "Cherry tomatoes"),
            t!("Сметана 15%", "Sour cream 15%"),
            t!("Огурцы", "Cucumbers"),
            t!("Гречка", "Buckwheat"),
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
    }
}

/// The answer to «творог, яйца, кабачок» (lunch and dinner on 905 ккал).
pub fn answer() -> &'static str {
    t!(
        "**Обед ~14:30 — Оладьи из кабачка с творогом**\n\n\
         • Кабачок — 250 г\n• Творог 5% — 150 г\n• Яйцо — 1 шт.\n• Мука цельнозерновая — 30 г\n\n\
         Приготовление\n\n1. Натереть кабачок, отжать сок.\n2. Смешать с творогом, яйцом и мукой.\n\
         3. Жарить на сухой сковороде по 3 минуты с каждой стороны.\n\n\
         **~420 ккал** · Б 33 · Ж 14 · У 38\n\n\
         **Ужин ~19:00 — Гречка с индейкой и помидорами**\n\n\
         • Гречка — 70 г сухой\n• Индейка копчёная — 100 г\n• Помидоры черри — 150 г\n\n\
         **~455 ккал** · Б 39 · Ж 6 · У 56\n\n\
         Приём · ккал · Б · Ж · У\nОбед · 420 · 33 · 14 · 38\nУжин · 455 · 39 · 6 · 56\n**Итого** · 875 · 72 · 20 · 94\n\n\
         🛒 **Докупить:** зелень",
        "**Lunch ~2:30 pm — Zucchini and cottage cheese fritters**\n\n\
         • Zucchini — 250 g\n• Cottage cheese 5% — 150 g\n• Egg — 1\n• Whole-wheat flour — 30 g\n\n\
         Cooking\n\n1. Grate the zucchini and squeeze out the juice.\n2. Mix with the cottage cheese, the egg and the flour.\n\
         3. Fry in a dry pan, 3 minutes a side.\n\n\
         **~420 kcal** · P 33 · F 14 · C 38\n\n\
         **Dinner ~7 pm — Buckwheat with turkey and tomatoes**\n\n\
         • Buckwheat — 70 g dry\n• Smoked turkey — 100 g\n• Cherry tomatoes — 150 g\n\n\
         **~455 kcal** · P 39 · F 6 · C 56\n\n\
         Meal · kcal · P · F · C\nLunch · 420 · 33 · 14 · 38\nDinner · 455 · 39 · 6 · 56\n**Total** · 875 · 72 · 20 · 94\n\n\
         🛒 **To buy:** fresh herbs"
    )
}

/// The answer to a follow-up.
fn follow_up_answer() -> &'static str {
    t!(
        "**Ужин ~19:00 — Запеканка из творога и кабачка, без духовки**\n\n\
         • Кабачок — 200 г\n• Творог 5% — 150 г\n• Яйцо — 2 шт.\n\n\
         Приготовление\n\n1. Смешать всё, посолить.\n2. Готовить под крышкой на сковороде 15 минут.\n\n\
         **~430 ккал** · Б 41 · Ж 20 · У 18",
        "**Dinner ~7 pm — Cottage cheese and zucchini bake, no oven**\n\n\
         • Zucchini — 200 g\n• Cottage cheese 5% — 150 g\n• Eggs — 2\n\n\
         Cooking\n\n1. Mix everything, add salt.\n2. Cook covered in a pan for 15 minutes.\n\n\
         **~430 kcal** · P 41 · F 20 · C 18"
    )
}

/// The answer to «Из купленного».
fn purchases_answer() -> &'static str {
    t!(
        "**Обед ~14:30 — Бутерброды с индейкой и огурцом**\n\n\
         • Хлеб бородинский — 2 ломтика (60 г)\n• Индейка копчёная — 80 г\n• Огурцы — 100 г\n\n\
         **~280 ккал** · Б 22 · Ж 4 · У 36",
        "**Lunch ~2:30 pm — Turkey and cucumber sandwiches**\n\n\
         • Rye bread — 2 slices (60 g)\n• Smoked turkey — 80 g\n• Cucumbers — 100 g\n\n\
         **~280 kcal** · P 22 · F 4 · C 36"
    )
}

/// The gallery: S41 opens on the remainder and the purchases, S41b shows the answer to what is at home.
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    let thread = match screen {
        ScreenId::S41 => Thread::default(),
        ScreenId::S41b => Thread::staged(
            pantry(),
            vec![Turn {
                said: pantry().to_string(),
                voice: None,
                answer: Some(answer().to_string()),
            }],
        ),
        _ => return,
    };
    stores
        .recipe
        .update(cx, |r, cx| r.stage(Some(context()), thread, cx));
}

/// The mock server's answers to S41: the remainder at once, a recipe after a moment of «thinking».
pub fn answer_intent(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadRecipeContext => {
            let recipe = stores.recipe.clone();
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = recipe.update(cx, |r, cx| r.set_context(context(), cx));
            });
            true
        }
        Intent::SuggestRecipe {
            use_purchases,
            follow_up,
            ..
        } => {
            let text = if !follow_up.is_empty() {
                follow_up_answer()
            } else if *use_purchases {
                purchases_answer()
            } else {
                answer()
            };
            let recipe = stores.recipe.clone();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1200))
                    .await;
                let _ = recipe.update(cx, |r, cx| r.answered(text.to_string(), None, cx));
            })
            .detach();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        i18n::{Locale, with_locale},
        screens::recipe::model::{Block, blocks},
    };

    fn cyrillic(s: &str) -> bool {
        s.chars().any(|c| matches!(c, 'А'..='я' | 'Ё' | 'ё'))
    }

    /// The mock's remainder is the mock day's: 1 972 − 1 067 = 905, Б 151 − 66, Ж 63 − 46, У 232 − 93.
    #[test]
    fn the_remainder_is_the_mock_days() {
        let d = crate::mock::today();
        let c = context();
        assert_eq!(c.kcal, d.plate.effective - d.plate.eaten);
        assert_eq!((c.protein, c.fat, c.carbs), (151 - 66, 63 - 46, 232 - 93));
    }

    #[test]
    fn the_mock_answers_in_both_languages_and_fit_the_remainder() {
        for (l, ru) in [(Locale::Ru, true), (Locale::En, false)] {
            with_locale(l, || {
                for text in [answer(), follow_up_answer(), purchases_answer(), pantry()] {
                    assert_eq!(cyrillic(text), ru, "{text}");
                }
                for p in context().purchases {
                    assert_eq!(cyrillic(&p), ru, "{p}");
                }
                let b = blocks(answer());
                assert!(matches!(&b[0], Block::Heading(h) if h.contains(t!("Оладьи", "fritters"))));
                assert!(
                    b.iter()
                        .any(|x| matches!(x, Block::Item { marker, .. } if marker == "3."))
                );
            });
        }
        // 875 of 905.
        assert!(875 <= context().kcal);
    }
}
