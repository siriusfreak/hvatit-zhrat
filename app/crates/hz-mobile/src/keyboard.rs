//! `app.keyboard` on both phones: hz-ui asks once per frame for what the focused field needs
//! (`hz_ui::keyboard`), gpui-mobile does it. A show is done at once; a hide waits, so that a focus that comes back
//! within a frame or two (a tap that leaves one field and lands on another) never takes the keyboard down.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hz_core::platform::KeyboardKind;
use serde_json::Value;

/// A hide waits this long for a show that takes it back.
pub(crate) const HIDE_GRACE: Duration = Duration::from_millis(80);

/// The order of the requests: a hide goes ahead only if nothing was asked after it.
#[derive(Default)]
pub(crate) struct Keyboard {
    generation: u64,
    /// The layout last asked for.
    kind: Option<KeyboardKind>,
}

impl Keyboard {
    /// True when the layout changes: UIKit keeps the old one on a keyboard that is up until it is told to reload.
    pub(crate) fn show(&mut self, kind: KeyboardKind) -> bool {
        self.generation += 1;
        self.kind.replace(kind).is_some_and(|k| k != kind)
    }

    /// The generation the delayed hide must still find.
    pub(crate) fn hide(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub(crate) fn still(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

static KEYBOARD: Mutex<Keyboard> = Mutex::new(Keyboard {
    generation: 0,
    kind: None,
});

pub(crate) fn state() -> MutexGuard<'static, Keyboard> {
    KEYBOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The arguments of `app.keyboard` (BRIDGE.md): the layout to show, or None to hide.
pub(crate) fn request(args: &Value) -> Option<KeyboardKind> {
    args.get("show")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        .then(|| match args.get("kind").and_then(Value::as_str) {
            Some("number") => KeyboardKind::Number,
            Some("decimal") => KeyboardKind::Decimal,
            Some("email") => KeyboardKind::Email,
            _ => KeyboardKind::Default,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_show_takes_back_the_hide_before_it() {
        // «Blur», then «Focus» of the next field while the hide waits.
        let mut k = Keyboard::default();
        k.show(KeyboardKind::Default);
        let hide = k.hide();
        assert!(k.still(hide));
        k.show(KeyboardKind::Default);
        assert!(!k.still(hide), "the show after it cancels the hide");
        // A field left for good, however soon after its show.
        k.show(KeyboardKind::Default);
        let hide = k.hide();
        assert!(k.still(hide));
        // Of two hides the last one counts.
        let last = k.hide();
        assert!(!k.still(hide) && k.still(last));
    }

    #[test]
    fn a_field_of_another_layout_reloads_the_keyboard() {
        let mut k = Keyboard::default();
        assert!(!k.show(KeyboardKind::Default));
        assert!(!k.show(KeyboardKind::Default));
        assert!(k.show(KeyboardKind::Number));
        assert!(k.show(KeyboardKind::Default));
    }

    #[test]
    fn arguments_are_read_as_the_bridge_says() {
        assert_eq!(
            request(&json!({"show": true, "kind": "decimal"})),
            Some(KeyboardKind::Decimal)
        );
        assert_eq!(
            request(&json!({"show": true, "kind": "number"})),
            Some(KeyboardKind::Number)
        );
        assert_eq!(request(&json!({})), Some(KeyboardKind::Default));
        assert_eq!(request(&json!({"show": false, "kind": "number"})), None);
    }
}
