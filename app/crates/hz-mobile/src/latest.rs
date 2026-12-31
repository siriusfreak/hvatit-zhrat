//! A value the native side reports from any thread, handed to hz-ui on the gpui thread: only the last one counts,
//! it may come before the window exists, and the gpui thread wakes only when it changes. Never applied from the
//! native call itself: UIKit and the Activity may call while gpui is in the middle of an update.

use std::sync::{Mutex, MutexGuard, PoisonError};

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{AnyWindowHandle, App, Window};

struct Shared<T> {
    value: Option<T>,
    /// Wakes [`Latest::follow`]'s task.
    wake: Option<UnboundedSender<()>>,
}

pub(crate) struct Latest<T>(Mutex<Shared<T>>);

impl<T: Copy + PartialEq + Send + 'static> Latest<T> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Shared {
            value: None,
            wake: None,
        }))
    }

    fn shared(&self) -> MutexGuard<'_, Shared<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The native side's word: kept, and the gpui task woken if it is a new one.
    pub(crate) fn publish(&self, value: T) {
        let mut s = self.shared();
        if s.value == Some(value) {
            return;
        }
        s.value = Some(value);
        if let Some(tx) = &s.wake {
            let _ = tx.unbounded_send(());
        }
    }

    pub(crate) fn get(&self) -> Option<T> {
        self.shared().value
    }

    /// `apply` now (when there is a value already, so the first frame has it) and after every change, for the life
    /// of `window`.
    pub(crate) fn follow(
        &'static self,
        window: AnyWindowHandle,
        cx: &mut App,
        apply: fn(T, &mut Window, &mut App),
    ) {
        let (tx, mut rx) = unbounded();
        self.shared().wake = Some(tx);
        if let Some(v) = self.get() {
            let _ = window.update(cx, |_, w, cx| apply(v, w, cx));
        }
        cx.spawn(async move |cx| {
            while rx.next().await.is_some() {
                let Some(v) = self.get() else { continue };
                if cx
                    .update(|cx| window.update(cx, |_, w, cx| apply(v, w, cx)))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_value_wins_and_wakes_once_per_change() {
        let latest = Latest::<i32>::new();
        latest.publish(1);
        assert_eq!(latest.get(), Some(1), "kept until somebody follows");
        let (tx, mut rx) = unbounded();
        latest.shared().wake = Some(tx);
        latest.publish(1);
        latest.publish(2);
        latest.publish(2);
        latest.publish(3);
        assert_eq!(latest.get(), Some(3));
        let mut wakes = 0;
        while let Ok(()) = rx.try_recv() {
            wakes += 1;
        }
        assert_eq!(wakes, 2, "the same value again wakes nobody");
    }
}
