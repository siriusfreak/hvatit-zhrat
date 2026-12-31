//! «Вода» (S31): the entries of the day and the pace, their store, the screen and its amount sheet; the person's
//! containers (ADR-0005): their store, the list S43, the editor S44 and the amount sheet S45.

pub mod containers;
pub mod editor;
pub mod list;
pub mod mock;
pub mod model;
pub mod store;
#[allow(clippy::module_inception)]
pub mod water;
