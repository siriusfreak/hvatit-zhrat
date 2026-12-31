//! «Что приготовить» (S41): meals for what is left of today's norm, from what is at home or was bought (the bot's
//! 🍳 Рецепт over `RecipeService`), their store, the screen and the mock's answers.

pub mod mock;
pub mod model;
#[allow(clippy::module_inception)]
pub mod recipe;
pub mod store;
