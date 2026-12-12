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
