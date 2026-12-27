//! Fan-out of platform events (deep links, notification taps, lifecycle) to subscribers, and [`Observable`]
//! values (session state, photo progress) the UI re-renders from.
use std::sync::{Arc, Mutex, PoisonError};

use futures::channel::mpsc;

use crate::platform::PlatformEvent;

#[derive(Clone, Default)]
pub struct EventBus {
    subs: Arc<Mutex<Vec<mpsc::UnboundedSender<PlatformEvent>>>>,
    /// Events that arrived before anyone subscribed (a cold start from a notification tap).
    early: Arc<Mutex<Vec<PlatformEvent>>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn publish(&self, ev: PlatformEvent) {
        let mut subs = self.subs.lock().unwrap_or_else(PoisonError::into_inner);
        subs.retain(|s| !s.is_closed());
        if subs.is_empty() {
            self.early
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(ev);
            return;
        }
        subs.retain(|s| s.unbounded_send(ev.clone()).is_ok());
    }

    /// A new subscriber also receives the events that were waiting for the first one.
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<PlatformEvent> {
        let (tx, rx) = mpsc::unbounded();
        for ev in self
            .early
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            let _ = tx.unbounded_send(ev);
        }
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(tx);
        rx
    }
}

/// A value with change notifications: [`get`](Self::get) reads a snapshot; [`subscribe`](Self::subscribe)
/// yields the current value at once and then every change (a slow reader may skip intermediate values only by
/// draining them itself; nothing is dropped).
pub struct Observable<T> {
    inner: Arc<Mutex<ObsInner<T>>>,
}

struct ObsInner<T> {
    value: T,
    subs: Vec<mpsc::UnboundedSender<T>>,
}

impl<T> Clone for Observable<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T: Clone + PartialEq + Send + 'static> Observable<T> {
    pub fn new(value: T) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ObsInner {
                value,
                subs: Vec::new(),
            })),
        }
    }

    pub fn get(&self) -> T {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .value
            .clone()
    }

    /// Replaces the value; subscribers hear about it only when it changed.
    pub fn set(&self, value: T) {
        self.update(|v| *v = value);
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let before = g.value.clone();
        let out = f(&mut g.value);
        if g.value != before {
            let v = g.value.clone();
            g.subs.retain(|s| s.unbounded_send(v.clone()).is_ok());
        }
        out
    }

    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<T> {
        let (tx, rx) = mpsc::unbounded();
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = tx.unbounded_send(g.value.clone());
        g.subs.push(tx);
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;

    #[test]
    fn early_events_reach_the_first_subscriber() {
        let bus = EventBus::new();
        bus.publish(PlatformEvent::PhotosChanged);
        let mut rx = bus.subscribe();
        bus.publish(PlatformEvent::Lifecycle {
            state: "foreground".into(),
        });
        let got: Vec<_> =
            futures::executor::block_on(async { vec![rx.next().await, rx.next().await] });
        assert_eq!(got[0], Some(PlatformEvent::PhotosChanged));
        assert_eq!(
            got[1],
            Some(PlatformEvent::Lifecycle {
                state: "foreground".into()
            })
        );
    }

    #[test]
    fn dropped_subscribers_do_not_swallow_events() {
        let bus = EventBus::new();
        drop(bus.subscribe());
        bus.publish(PlatformEvent::PhotosChanged);
        let mut rx = bus.subscribe();
        assert_eq!(
            futures::executor::block_on(rx.next()),
            Some(PlatformEvent::PhotosChanged)
        );
    }

    #[test]
    fn observable_sends_current_then_changes() {
        let o = Observable::new(1);
        let rx = o.subscribe();
        o.set(1); // unchanged: no event
        o.set(2);
        o.update(|v| *v += 1);
        drop(o);
        let got: Vec<i32> = futures::executor::block_on(rx.collect());
        assert_eq!(got, vec![1, 2, 3]);
    }
}
