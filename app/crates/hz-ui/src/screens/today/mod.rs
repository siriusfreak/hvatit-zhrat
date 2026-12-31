//! The day: «Сегодня» and its morning (S17/S18), and the feed of the days before it under it (S17b–S17d). The add
//! and voice sheets (S19/S20) are in [`crate::screens::capture`], a meal and its grams (S21/S22) in
//! [`crate::screens::meal`], history and past days (S23/S24) in [`crate::screens::history`].

pub mod carry;
pub mod feed;
pub mod mock;
#[allow(clippy::module_inception)]
pub mod today;
