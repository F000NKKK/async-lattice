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
fn latest_registration_wins_and_wake_consumes_slot() {
    let slot = WakerSlot::new();
    let first = Arc::new(Counter::default());
    let last = Arc::new(Counter::default());
    slot.register(&Waker::from(first.clone()));
    slot.register(&Waker::from(last.clone()));
    slot.wake();
    slot.wake();
    assert_eq!(first.0.load(Ordering::SeqCst), 0);
    assert_eq!(last.0.load(Ordering::SeqCst), 1);
    assert!(slot.take().is_none());
}

#[test]
fn panicking_wake_does_not_poison_slot() {
    struct Panic;
    impl Wake for Panic {
        fn wake(self: Arc<Self>) {
            panic!("foreign wake");
        }
    }
    let slot = WakerSlot::default();
    slot.register(&Waker::from(Arc::new(Panic)));
    slot.wake();
    let counter = Arc::new(Counter::default());
    slot.register(&Waker::from(counter.clone()));
    slot.wake();
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
}

#[test]
fn panic_payload_destructor_cannot_interrupt_wake_cleanup() {
    struct Payload;
    impl Drop for Payload {
        fn drop(&mut self) {
            panic!("payload destructor");
        }
    }
    struct Panic;
    impl Wake for Panic {
        fn wake(self: Arc<Self>) {
            std::panic::panic_any(Payload);
        }
    }

    let slot = WakerSlot::new();
    slot.register(&Waker::from(Arc::new(Panic)));
    slot.wake();
    assert!(slot.take().is_none());

    let counter = Arc::new(Counter::default());
    slot.register(&Waker::from(counter.clone()));
    slot.wake();
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
}

#[test]
fn unchanged_registration_and_owned_transfer_avoid_clone_callbacks() {
    static CLONES: AtomicUsize = AtomicUsize::new(0);
    let slot = WakerSlot::new();
    let waker = crate::testsupport::clone_counting_waker(&CLONES);
    slot.register(&waker);
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);
    for _ in 0..1024 {
        slot.register(&waker);
    }
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);

    slot.wake();
    slot.register_owned(waker);
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);
    slot.wake();
}

#[test]
fn caught_panic_payload_releases_owned_resources() {
    struct Panic(Arc<AtomicUsize>);
    struct Payload(Arc<AtomicUsize>);
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl Wake for Panic {
        fn wake(self: Arc<Self>) {
            std::panic::panic_any(Payload(Arc::clone(&self.0)));
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let slot = WakerSlot::new();
    for _ in 0..32 {
        slot.register_owned(Waker::from(Arc::new(Panic(Arc::clone(&drops)))));
        slot.wake();
    }
    assert_eq!(drops.load(Ordering::SeqCst), 32);
    assert_eq!(Arc::strong_count(&drops), 1);
}
