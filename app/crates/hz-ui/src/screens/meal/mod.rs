//! A saved meal (DESIGN.md S21 «Приём пищи»), its items (S22 «Позиция», also over S16 for a draft's item) and
//! S42 «Добавить продукт» (ADR-0004): the view-model, the store, the screens and the design's mock.

pub mod food;
pub mod grams;
#[allow(clippy::module_inception)]
pub mod meal;
pub mod mock;
pub mod model;
pub mod rows;
pub mod store;
