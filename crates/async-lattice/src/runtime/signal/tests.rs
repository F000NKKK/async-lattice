use super::*;
use std::{
    future::Future,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Wake, Waker},
};

#[test]
fn notification_between_snapshot_and_poll_is_retained() {
    let signal = ChangeSignal::new();
    let listener = signal.listen();
    signal.notify();
    assert!(listener.is_notified());
    crate::testsupport::block_on(listener.wait());
}

#[test]
fn later_generation_is_independent_of_previous_notification() {
    let signal = ChangeSignal::new();
    let first = signal.listen();
    signal.notify();
    let second = signal.listen();
    let mut wait = std::pin::pin!(second.wait());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(first.is_notified());
    assert!(!second.is_notified());
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    signal.notify();
    assert!(wait.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn notification_without_listeners_does_not_replace_generation() {
    let signal = ChangeSignal::new();
    let before = Arc::as_ptr(&signal.generation.lock().unwrap());
    signal.notify();
    let after = Arc::as_ptr(&signal.generation.lock().unwrap());
    assert_eq!(before, after);
    assert!(!signal.listen().is_notified());
}

#[derive(Default)]
struct Counter(AtomicUsize);

impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn cancellation_does_not_consume_another_listeners_change() {
    let signal = ChangeSignal::new();
    let first = signal.listen();
    let second = signal.listen();
    let cancelled = signal.listen();
    let counter = Arc::new(Counter::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    let mut a = Box::pin(first.wait());
    let mut b = Box::pin(second.wait());
    let mut c = Box::pin(cancelled.wait());
    assert!(a.as_mut().poll(&mut cx).is_pending());
    assert!(b.as_mut().poll(&mut cx).is_pending());
    assert!(c.as_mut().poll(&mut cx).is_pending());
    drop(c);
    drop(cancelled);
    signal.notify();
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
    assert!(a.as_mut().poll(&mut cx).is_ready());
    assert!(b.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn a_waker_can_listen_and_notify_reentrantly() {
    struct Reenter {
        signal: Arc<ChangeSignal>,
        successful: AtomicUsize,
    }

    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            let next = self.signal.listen();
            if !next.is_notified() {
                self.signal.notify();
                if next.is_notified() {
                    self.successful.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    }

    let signal = Arc::new(ChangeSignal::new());
    let listener = signal.listen();
    let reenter = Arc::new(Reenter {
        signal: signal.clone(),
        successful: AtomicUsize::new(0),
    });
    let waker = Waker::from(reenter.clone());
    let mut cx = Context::from_waker(&waker);
    let mut wait = std::pin::pin!(listener.wait());
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    signal.notify();
    assert!(wait.as_mut().poll(&mut cx).is_ready());
    assert!(!signal.listen().is_notified());
    assert_eq!(reenter.successful.load(Ordering::SeqCst), 1);
}

#[test]
fn cancelling_a_wait_allows_the_same_listener_to_wait_again() {
    let signal = ChangeSignal::new();
    let listener = signal.listen();
    let mut cx = Context::from_waker(Waker::noop());
    let mut wait = Box::pin(listener.wait());
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    drop(wait);
    signal.notify();
    crate::testsupport::block_on(listener.wait());
}
