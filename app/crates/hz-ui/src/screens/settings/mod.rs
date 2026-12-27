//! Settings, reminders, account deletion (S32–S34) and Settings → Здоровье, plus the account the entry,
//! onboarding, settings and admin screens share: its view-models ([`model`]), its store ([`account`]) and the
//! design's mock of it ([`mock`]).

pub mod account;
pub mod delete;
pub mod health;
pub mod mock;
pub mod model;
pub mod reminders;
#[allow(clippy::module_inception)]
pub mod settings;
