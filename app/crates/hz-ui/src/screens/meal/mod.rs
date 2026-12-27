//! A saved meal (DESIGN.md S21 «Приём пищи») and the grams of its items (S22 «Граммы», also over S16 for a
//! draft's item): the view-model, the store, the screens and the design's mock.

pub mod grams;
#[allow(clippy::module_inception)]
pub mod meal;
pub mod mock;
pub mod model;
pub mod rows;
pub mod store;
