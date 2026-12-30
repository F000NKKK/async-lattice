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
fn notification_without_listeners_does_not_replace_state() {
    let signal = ChangeSignal::new();
    let before = Arc::as_ptr(&signal.state);
    signal.notify();
    assert_eq!(before, Arc::as_ptr(&signal.state));
    assert_eq!(signal.state.lock().unwrap().waiters.buffer_storage().1, 0);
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
    let mut a = std::pin::pin!(first.wait());
    let mut b = std::pin::pin!(second.wait());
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

#[test]
fn repeated_generations_reuse_the_same_registration_buffers() {
    let signal = ChangeSignal::new();
    let mut cx = Context::from_waker(Waker::noop());
    let mut warmed = None;
    for round in 0..1024 {
        let listener = signal.listen();
        let mut wait = std::pin::pin!(listener.wait());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        signal.notify();
        assert!(wait.as_mut().poll(&mut cx).is_ready());
        let state = signal.state.lock().unwrap();
        assert_eq!(state.waiters.live_count(), 0);
        let (a, ac, b, bc) = state.waiters.buffer_storage();
        let mut storage = [(a, ac), (b, bc)];
        storage.sort_unstable();
        if round == 1 {
            warmed = Some(storage);
        } else if let Some(expected) = warmed {
            assert_eq!(storage, expected);
        }
    }
}

#[test]
fn listener_survives_signal_drop_without_an_implicit_notification() {
    let listener = ChangeSignal::new().listen();
    let mut cx = Context::from_waker(Waker::noop());
    let mut wait = Box::pin(listener.wait());
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    drop(wait);
    assert!(!listener.is_notified());
    assert_eq!(listener.state.lock().unwrap().waiters.live_count(), 0);
}

#[test]
fn overlapping_notification_does_not_mark_later_listener_ready() {
    use std::sync::Barrier;

    struct BlockingWake {
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
    }
    impl Wake for BlockingWake {
        fn wake(self: Arc<Self>) {
            self.entered.wait();
            self.release.wait();
        }
    }

    let signal = ChangeSignal::new();
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let first = signal.listen();
    let waker = Waker::from(Arc::new(BlockingWake {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    }));
    let mut first_wait = std::pin::pin!(first.wait());
    assert!(
        first_wait
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| signal.notify());
        entered.wait();
        let second = signal.listen();
        let mut second_wait = std::pin::pin!(second.wait());
        let mut cx = Context::from_waker(Waker::noop());
        let pending = second_wait.as_mut().poll(&mut cx).is_pending();
        signal.notify();
        let second_ready = second_wait.as_mut().poll(&mut cx).is_ready();
        let third = signal.listen();
        let mut third_wait = std::pin::pin!(third.wait());
        let third_pending = third_wait.as_mut().poll(&mut cx).is_pending();
        release.wait();
        worker.join().unwrap();
        assert!(pending && second_ready && third_pending);
        assert!(third_wait.as_mut().poll(&mut cx).is_pending());
        signal.notify();
        assert!(third_wait.as_mut().poll(&mut cx).is_ready());
    });
}
