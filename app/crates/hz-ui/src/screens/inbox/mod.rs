//! «Нашлось» and the draft (S13–S16): the stack of cards with every status of a draft, its order and its swipes, the
//! draft with its correction thread, and the mock of S16.

pub mod card;
pub mod deck;
pub mod draft;
#[allow(clippy::module_inception)]
pub mod inbox;
pub mod mock;
pub mod sheets;
pub mod swipe;
