use super::*;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    task::{Wake, Waker},
};

#[test]
fn exact_capacity_fifo_and_sender_drop() {
    let (sender, mut receiver) = bounded(2);
    assert_eq!(sender.try_send(1), Ok(()));
    assert_eq!(sender.try_send(2), Ok(()));
    assert_eq!(sender.try_send(3), Err(TrySendError::Full(3)));
    drop(sender);
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(1)));
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(2)));
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
}

#[test]
fn closing_returns_unsent_items_and_discarded_values() {
    let (sender, mut receiver) = bounded(1);
    assert_eq!(sender.try_send(1), Ok(()));
    receiver.close();
    receiver.close();
    assert_eq!(sender.try_send(2), Err(TrySendError::Disconnected(2)));
    assert_eq!(sender.send_blocking(3), Err(3));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
}

#[test]
fn blocking_send_resumes_after_receive() {
    let (sender, mut receiver) = bounded(1);
    assert_eq!(sender.try_send(1), Ok(()));
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| sender.send_blocking(2));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(1)));
        assert_eq!(worker.join().unwrap(), Ok(()));
        assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(2)));
    });
}

#[test]
fn blocking_send_returns_on_receiver_drop() {
    let (sender, receiver) = bounded(1);
    assert_eq!(sender.try_send(1), Ok(()));
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| sender.send_blocking(2));
        drop(receiver);
        assert_eq!(worker.join().unwrap(), Err(2));
    });
}

#[derive(Default)]
struct Counter(AtomicUsize);

impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn send_and_sender_drop_wake_pending_consumer() {
    let (sender, mut receiver) = bounded(1);
    let counter = Arc::new(Counter::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(receiver.poll_recv(&mut cx).is_pending());
    assert_eq!(sender.try_send(1), Ok(()));
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(1)));
    assert!(receiver.poll_recv(&mut cx).is_pending());
    drop(sender);
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
}

#[test]
fn queued_value_destructors_run_outside_state_lock() {
    struct Probe {
        shared: std::sync::Weak<Shared<Probe>>,
        unlocked: Arc<AtomicUsize>,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            if let Some(shared) = self.shared.upgrade()
                && shared.state.try_lock().is_ok()
            {
                self.unlocked.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    let (sender, mut receiver) = bounded(2);
    let unlocked = Arc::new(AtomicUsize::new(0));
    for _ in 0..2 {
        assert!(
            sender
                .try_send(Probe {
                    shared: Arc::downgrade(&sender.shared),
                    unlocked: unlocked.clone(),
                })
                .is_ok()
        );
    }
    receiver.close();
    assert_eq!(unlocked.load(Ordering::SeqCst), 2);
}

#[test]
#[should_panic(expected = "FIFO capacity must be positive")]
fn zero_capacity_rejected() {
    let _ = bounded::<()>(0);
}

#[test]
fn ready_poll_releases_registration_before_delayed_producer_wake() {
    let (sender, mut receiver) = bounded(1);
    let counter = Arc::new(Counter::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(receiver.poll_recv(&mut cx).is_pending());

    // Model a producer preempted between unlocking its queue and calling wake.
    sender.shared.lock().queue.push_back(7);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(7)));
    assert!(sender.shared.consumer.take().is_none());
    sender.shared.consumer.wake();
    assert_eq!(counter.0.load(Ordering::SeqCst), 0);

    assert!(receiver.poll_recv(&mut cx).is_pending());
    assert_eq!(sender.try_send(8), Ok(()));
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(8)));
}

#[test]
fn concurrent_producer_and_consumer_preserve_order_under_backpressure() {
    const COUNT: usize = 10_000;
    std::thread::scope(|scope| {
        let (sender, mut receiver) = bounded(7);
        let worker = scope.spawn(move || {
            for item in 0..COUNT {
                sender.send_blocking(item).unwrap();
            }
        });
        crate::testsupport::block_on(async {
            for expected in 0..COUNT {
                let item = std::future::poll_fn(|cx| receiver.poll_recv(cx)).await;
                assert_eq!(item, Some(expected));
            }
            assert_eq!(
                std::future::poll_fn(|cx| receiver.poll_recv(cx)).await,
                None
            );
        });
        worker.join().unwrap();
    });
}
