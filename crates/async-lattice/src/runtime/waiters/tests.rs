use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::Wake,
};

#[derive(Default)]
struct Counter(AtomicUsize);

impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn registration_repoll_and_cancel_keep_one_live_entry() {
    let mut registry = WaiterRegistry::new();
    let mut key = None;
    let first = Arc::new(Counter::default());
    let last = Arc::new(Counter::default());
    assert!(registry.register(&mut key, Waker::from(first)).is_none());
    assert!(
        registry
            .register(&mut key, Waker::from(last.clone()))
            .is_some()
    );
    assert_eq!(registry.live_count(), 1);
    assert_eq!(registry.registered_slots(), 1);
    assert!(registry.remove(&mut key).is_some());
    assert!(key.is_none());
    assert_eq!(registry.live_count(), 0);
    assert!(registry.start_drain().is_none());
    assert_eq!(registry.registered_slots(), 0);
    assert_eq!(last.0.load(Ordering::SeqCst), 0);
}

#[test]
fn overlapping_drain_preserves_waiters_and_recycles_buffers() {
    let mut registry = WaiterRegistry::new();
    let counter = Arc::new(Counter::default());
    let mut first = None;
    let mut second = None;
    registry.register(&mut first, Waker::from(counter.clone()));
    let mut drained = registry.start_drain().unwrap();
    registry.register(&mut second, Waker::from(counter.clone()));
    assert!(registry.start_drain().is_none());
    assert!(registry.remove(&mut first).is_none());
    wake_drained(&mut drained);
    assert!(registry.finish_drain(&mut drained));
    wake_drained(&mut drained);
    assert!(!registry.finish_drain(&mut drained));
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
    assert!(!registry.is_draining());
    assert!(registry.remove(&mut second).is_none());

    let (a, ac, b, bc) = registry.buffer_storage();
    assert!(ac > 0 && bc > 0 && a != b);
    registry.register(&mut first, Waker::from(counter.clone()));
    let mut drained = registry.start_drain().unwrap();
    wake_drained(&mut drained);
    assert!(!registry.finish_drain(&mut drained));
    let (c, cc, d, dc) = registry.buffer_storage();
    assert_eq!((a, ac, b, bc), (d, dc, c, cc));
}

#[test]
fn unwind_reset_returns_new_waiters_and_allows_next_drain() {
    let mut registry = WaiterRegistry::new();
    let counter = Arc::new(Counter::default());
    let mut first = None;
    let mut second = None;
    registry.register(&mut first, Waker::from(counter.clone()));
    let mut drained = registry.start_drain().unwrap();
    registry.register(&mut second, Waker::from(counter.clone()));
    wake_drained(&mut drained);
    let mut stranded = registry.abort_drain().unwrap();
    wake_drained(&mut stranded);
    assert!(!registry.is_draining());
    assert_eq!(registry.live_count(), 0);
    assert!(registry.remove(&mut second).is_none());
    registry.register(&mut first, Waker::from(counter.clone()));
    let mut next = registry.start_drain().unwrap();
    wake_drained(&mut next);
    assert!(!registry.finish_drain(&mut next));
    assert_eq!(counter.0.load(Ordering::SeqCst), 3);
}

#[test]
fn dense_registration_advances_cursor_and_reuses_cancelled_slots() {
    const COUNT: usize = 4096;
    let mut registry = WaiterRegistry::new();
    let mut keys = vec![None; COUNT];
    let counter = Arc::new(Counter::default());

    for (idx, key) in keys.iter_mut().enumerate() {
        assert!(
            registry
                .register(key, Waker::from(counter.clone()))
                .is_none()
        );
        assert_eq!(registry.next_free, idx + 1);
    }
    assert_eq!(registry.live_count(), COUNT);
    assert_eq!(registry.registered_slots(), COUNT);

    for idx in (0..COUNT).step_by(2) {
        assert!(registry.remove(&mut keys[idx]).is_some());
    }
    assert_eq!(registry.live_count(), COUNT / 2);
    assert_eq!(registry.next_free, 0);
    for idx in (0..COUNT).step_by(2) {
        assert!(
            registry
                .register(&mut keys[idx], Waker::from(counter.clone()))
                .is_none()
        );
        assert_eq!(keys[idx].unwrap().1, idx);
    }
    assert_eq!(registry.live_count(), COUNT);
    assert_eq!(registry.registered_slots(), COUNT);
    let mut drained = registry.start_drain().unwrap();
    assert_eq!(registry.next_free, 0);
    wake_drained(&mut drained);
    assert!(!registry.finish_drain(&mut drained));
    assert_eq!(counter.0.load(Ordering::SeqCst), COUNT);

    // Every old key is stale after a drain, even when its index is reused.
    registry.register(&mut keys[0], Waker::from(counter.clone()));
    assert!(registry.remove(&mut keys[1]).is_none());
    assert_eq!(registry.live_count(), 1);
    assert!(registry.remove(&mut keys[0]).is_some());
    assert!(registry.start_drain().is_none());
    assert_eq!(registry.next_free, 0);
}

#[test]
fn cursor_resets_for_overlapping_and_aborted_drains() {
    let mut registry = WaiterRegistry::new();
    let mut first = None;
    let mut second = None;
    registry.register(&mut first, Waker::noop().clone());
    let mut drained = registry.start_drain().unwrap();
    registry.register(&mut second, Waker::noop().clone());
    assert_eq!(registry.next_free, 1);
    assert!(registry.start_drain().is_none());
    wake_drained(&mut drained);
    assert!(registry.finish_drain(&mut drained));
    assert_eq!(registry.next_free, 0);

    registry.register(&mut first, Waker::noop().clone());
    assert_eq!(registry.next_free, 1);
    let mut aborted = registry.abort_drain().unwrap();
    assert_eq!(registry.next_free, 0);
    wake_drained(&mut aborted);
    wake_drained(&mut drained);
    registry.register(&mut first, Waker::noop().clone());
    assert_eq!(registry.next_free, 1);
    assert_eq!(registry.live_count(), 1);
}

#[test]
fn borrowed_match_rejects_cancelled_and_previous_generation_keys() {
    let mut registry = WaiterRegistry::new();
    let mut key = None;
    let counter = Arc::new(Counter::default());
    // Use one concrete task and clone its waker. The noop waker's clone
    // need not compare equal through Waker::will_wake across codegen units.
    let waker = Waker::from(Arc::clone(&counter));
    let other = Waker::from(Arc::new(Counter::default()));
    assert!(!registry.matches(key, &waker));
    registry.register(&mut key, waker.clone());
    assert!(registry.matches(key, &waker));
    assert!(!registry.matches(key, &other));
    let old = key;

    let mut drained = registry.start_drain().unwrap();
    assert!(!registry.matches(old, &waker));
    wake_drained(&mut drained);
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    assert!(!registry.finish_drain(&mut drained));

    registry.register(&mut key, waker.clone());
    assert!(registry.matches(key, &waker));
    assert!(!registry.matches(old, &waker));
    let removed = key;
    registry.remove(&mut key);
    assert!(!registry.matches(removed, &waker));
}
