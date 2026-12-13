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

    // Model a ready queue before its consumer registration is removed.
    sender.shared.lock().queue.push_back(7);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(7)));
    assert!(sender.shared.lock().consumer.is_none());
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

#[test]
fn unchanged_pending_poll_does_not_clone_consumer_waker() {
    static CLONES: AtomicUsize = AtomicUsize::new(0);
    let (sender, mut receiver) = bounded(1);
    let waker = crate::testsupport::clone_counting_waker(&CLONES);
    let mut cx = Context::from_waker(&waker);
    for _ in 0..1024 {
        assert!(receiver.poll_recv(&mut cx).is_pending());
    }
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);
    assert_eq!(sender.try_send(7), Ok(()));
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(7)));
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);
}

#[test]
fn draining_closed_fifo_releases_queue_storage_while_receiver_lives() {
    let (sender, mut receiver) = bounded(64);
    for value in 0..64 {
        assert_eq!(sender.try_send(value), Ok(()));
    }
    drop(sender);
    let mut cx = Context::from_waker(Waker::noop());
    for value in 0..64 {
        assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(value)));
    }
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
    let state = receiver.shared.lock();
    assert_eq!(state.queue.capacity(), 0);
    assert!(state.consumer.is_none());
}

#[test]
fn multiple_blocking_producers_are_released_by_available_space() {
    let (sender, mut receiver) = bounded(2);
    assert_eq!(sender.try_send(0), Ok(()));
    assert_eq!(sender.try_send(1), Ok(()));
    std::thread::scope(|scope| {
        let first = scope.spawn(|| sender.send_blocking(2));
        let second = scope.spawn(|| sender.send_blocking(3));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while sender.shared.lock().blocked_senders != 2 {
            if std::time::Instant::now() >= deadline {
                receiver.close();
                panic!("producers did not reach backpressure");
            }
            std::thread::yield_now();
        }
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(0)));
        assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(1)));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::testsupport::block_on(async {
                let a = std::future::poll_fn(|cx| receiver.poll_recv(cx))
                    .await
                    .unwrap();
                let b = std::future::poll_fn(|cx| receiver.poll_recv(cx))
                    .await
                    .unwrap();
                [a, b]
            })
        }));
        if result.is_err() {
            receiver.close();
        }
        let mut values = result.unwrap();
        values.sort_unstable();
        assert_eq!(values, [2, 3]);
        assert_eq!(first.join().unwrap(), Ok(()));
        assert_eq!(second.join().unwrap(), Ok(()));
        assert_eq!(sender.shared.lock().blocked_senders, 0);
    });
}

#[test]
fn asynchronous_receive_cancellation_preserves_owned_items() {
    let (sender, mut receiver) = bounded(1);
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut recv = std::pin::pin!(receiver.recv());
        assert!(recv.as_mut().poll(&mut cx).is_pending());
    }
    assert!(sender.shared.lock().consumer.is_none());
    let item = Box::new([7_u8; 64]);
    let address = item.as_ptr();
    sender.try_send(item).unwrap();
    let received = crate::testsupport::block_on(receiver.recv()).unwrap();
    assert_eq!(received.as_ptr(), address);
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
    drop(sender);
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn try_recv_drains_closed_queue_in_order() {
    let (sender, mut receiver) = bounded(2);
    sender.try_send(1).unwrap();
    sender.try_send(2).unwrap();
    drop(sender);
    assert_eq!(receiver.try_recv(), Ok(1));
    assert_eq!(receiver.try_recv(), Ok(2));
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(receiver.shared.lock().queue.capacity(), 0);
}

#[test]
fn borrowed_producer_supports_concurrent_nonblocking_sends() {
    let (sender, mut receiver) = bounded(64);
    std::thread::scope(|scope| {
        for producer in 0..4 {
            let sender = &sender;
            scope.spawn(move || {
                for item in 0..16 {
                    sender.try_send(producer * 16 + item).unwrap();
                }
            });
        }
    });
    let mut received = Vec::new();
    while let Ok(item) = receiver.try_recv() {
        received.push(item);
    }
    received.sort_unstable();
    assert_eq!(received, (0..64).collect::<Vec<_>>());
}
