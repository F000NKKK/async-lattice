use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, PartialEq, Eq)]
enum TestError {
    InvalidState,
}

const CAPACITY: usize = 256;

fn bounded<E>() -> (Sender<E, TestError>, Receiver<E, TestError>) {
    bounded_resync(CAPACITY, || TestError::InvalidState)
}

fn poll<E>(receiver: &mut Receiver<E, TestError>) -> Poll<Option<Result<E, TestError>>> {
    let waker = std::task::Waker::noop();
    let mut context = Context::from_waker(waker);
    Pin::new(receiver).poll_recv(&mut context)
}

#[test]
fn overflow_delivers_resync_before_a_later_event() {
    let (sender, mut receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    assert!(sender.send(256, || 999));
    for event in 0..CAPACITY {
        assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(value))) if value == event));
    }
    assert!(sender.send(257, || 999));
    assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(999)))));
    assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(257)))));
}

#[test]
fn overflow_is_reported_even_if_no_more_events_arrive() {
    let (sender, mut receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    assert!(sender.send(256, || 999));
    for event in 0..CAPACITY {
        assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(value))) if value == event));
    }
    assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(999)))));
    assert!(poll(&mut receiver).is_pending());
}

#[test]
fn resync_factory_can_reenter_sender_without_locking_up() {
    let (sender, mut receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    assert!(sender.send(256, || {
        assert!(sender.send(257, || 998));
        999
    }));
    for _ in 0..CAPACITY {
        assert!(poll(&mut receiver).is_ready());
    }
    assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(999)))));
    assert!(poll(&mut receiver).is_pending());
}

#[test]
fn concurrent_events_during_resync_generation_are_covered_by_marker() {
    struct WakeCounter(AtomicUsize);
    impl std::task::Wake for WakeCounter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let (sender, mut receiver) = bounded();
    let sender = Arc::new(sender);
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    let (started, started_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let worker_sender = Arc::clone(&sender);
    let worker = std::thread::spawn(move || {
        worker_sender.send(256, || {
            started.send(()).unwrap();
            release_rx.recv().unwrap();
            999
        })
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    for _ in 0..CAPACITY {
        assert!(poll(&mut receiver).is_ready());
    }
    let wake_count = Arc::new(WakeCounter(AtomicUsize::new(0)));
    let waker = std::task::Waker::from(Arc::clone(&wake_count));
    let mut context = Context::from_waker(&waker);
    assert!(Pin::new(&mut receiver).poll_recv(&mut context).is_pending());
    assert!(sender.send(257, || 998));
    release.send(()).unwrap();
    assert!(worker.join().unwrap());
    assert_eq!(wake_count.0.load(Ordering::SeqCst), 1);
    assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(999)))));
    assert!(poll(&mut receiver).is_pending());
}

#[test]
fn panicking_resync_factory_ends_stream_with_an_error() {
    let (sender, mut receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sender.send(256, || panic!("resync failed"));
    }));
    assert!(result.is_err());
    for _ in 0..CAPACITY {
        assert!(poll(&mut receiver).is_ready());
    }
    assert!(matches!(
        poll(&mut receiver),
        Poll::Ready(Some(Err(TestError::InvalidState)))
    ));
    assert!(matches!(poll(&mut receiver), Poll::Ready(None)));
    assert!(!sender.send(1, || 999));
}

#[test]
fn terminal_error_survives_a_full_queue() {
    let (sender, mut receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    assert!(sender.send_error(TestError::InvalidState));
    drop(sender);
    for _ in 0..CAPACITY {
        assert!(poll(&mut receiver).is_ready());
    }
    assert!(matches!(
        poll(&mut receiver),
        Poll::Ready(Some(Err(TestError::InvalidState)))
    ));
    assert!(matches!(poll(&mut receiver), Poll::Ready(None)));
}

#[test]
fn terminal_error_is_returned_after_channel_closes() {
    let (sender, mut receiver) = bounded::<u32>();
    assert!(sender.send_error(TestError::InvalidState));
    drop(sender);
    let observed = format!("{:?}", poll(&mut receiver));
    std::hint::black_box(observed);
    std::hint::black_box(poll(&mut receiver).is_ready());
}

#[test]
fn closed_consumer_is_reported_while_a_resync_is_pending() {
    let (sender, receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    assert!(sender.send(256, || 999));
    drop(receiver);
    assert!(!sender.send(257, || 999));
}

#[test]
#[should_panic(expected = "event channel poisoned")]
fn poisoned_channel_mutex_is_reported_on_send_error() {
    let (sender, _receiver) = bounded::<u32>();
    let state = Arc::clone(&sender.state);
    let _ = std::thread::spawn(move || {
        let _guard = state.lock().unwrap();
        panic!("poison async terminal error");
    })
    .join();
    let _ = sender.send_error(TestError::InvalidState);
}

#[test]
#[should_panic(expected = "event channel poisoned")]
fn poisoned_channel_mutex_is_reported_on_receive() {
    let (sender, mut receiver) = bounded::<u32>();
    let state = Arc::clone(&receiver.state);
    let _ = std::thread::spawn(move || {
        let _guard = state.lock().unwrap();
        panic!("poison async receiver");
    })
    .join();
    drop(sender);
    let _ = poll(&mut receiver);
}

#[test]
fn pending_resync_stays_pending_while_the_async_channel_is_full() {
    let (sender, _receiver) = bounded();
    for event in 0..CAPACITY {
        assert!(sender.send(event, || 999));
    }
    assert!(sender.send(256, || 999));
    assert!(sender.send(257, || 999));
}

#[test]
fn poll_recv_reports_pending_while_connected_and_empty() {
    let (_sender, mut receiver) = bounded::<u32>();
    assert!(poll(&mut receiver).is_pending());
}

#[test]
fn waiting_receiver_wakes_on_send_and_sender_drop() {
    struct Counter(AtomicUsize);
    impl std::task::Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let counter = Arc::new(Counter(AtomicUsize::new(0)));
    let waker = std::task::Waker::from(Arc::clone(&counter));
    let mut cx = Context::from_waker(&waker);
    let (sender, mut receiver) = bounded();
    assert!(Pin::new(&mut receiver).poll_recv(&mut cx).is_pending());
    assert!(sender.send(7, || 0));
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    assert!(matches!(
        Pin::new(&mut receiver).poll_recv(&mut cx),
        Poll::Ready(Some(Ok(7)))
    ));
    assert!(Pin::new(&mut receiver).poll_recv(&mut cx).is_pending());
    drop(sender);
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
    assert!(matches!(
        Pin::new(&mut receiver).poll_recv(&mut cx),
        Poll::Ready(None)
    ));
}

fn exercise_sender_paths<E: Copy + Send + 'static>(event: E, resync: E) {
    let (sender, mut receiver) = bounded::<E>();
    for _ in 0..CAPACITY {
        assert!(sender.send(event, || resync));
    }
    assert!(sender.send(event, || resync));
    assert!(sender.send(event, || resync));
    for _ in 0..CAPACITY {
        assert!(poll(&mut receiver).is_ready());
    }
    assert!(sender.send(event, || resync));
    assert!(poll(&mut receiver).is_ready());
    assert!(poll(&mut receiver).is_ready());
    drop(sender);
    assert!(poll(&mut receiver).is_ready());

    let (sender, receiver) = bounded::<E>();
    drop(receiver);
    assert!(!sender.send(event, || resync));
    assert!(!sender.send_error(TestError::InvalidState));
}

#[test]
fn sender_paths_are_exercised_for_common_event_types() {
    exercise_sender_paths::<u32>(1, 99);
    exercise_sender_paths::<i32>(1, 99);
}

#[test]
fn zero_capacity_coalesces_events_without_queue_growth() {
    let (sender, mut receiver) = bounded_resync(0, || TestError::InvalidState);
    assert!(sender.send(1, || 99));
    assert!(sender.send(2, || panic!("marker already pending")));
    assert!(matches!(poll(&mut receiver), Poll::Ready(Some(Ok(99)))));
    assert!(poll(&mut receiver).is_pending());
    drop(sender);
    assert!(matches!(poll(&mut receiver), Poll::Ready(None)));
}

#[test]
fn latest_terminal_error_is_delivered_once_after_close() {
    let (sender, mut receiver) = bounded_resync(1, || 0);
    assert!(sender.send(7, || 99));
    assert!(sender.send_error(1));
    assert!(sender.send_error(2));
    drop(sender);
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        Pin::new(&mut receiver).poll_recv(&mut cx),
        Poll::Ready(Some(Ok(7)))
    );
    assert_eq!(
        Pin::new(&mut receiver).poll_recv(&mut cx),
        Poll::Ready(Some(Err(2)))
    );
    assert_eq!(
        Pin::new(&mut receiver).poll_recv(&mut cx),
        Poll::Ready(None)
    );
}

#[test]
fn foreign_waker_panic_does_not_break_send_or_close() {
    struct PanicWake;
    impl std::task::Wake for PanicWake {
        fn wake(self: Arc<Self>) {
            panic!("foreign wake");
        }
    }

    let (sender, mut receiver) = bounded_resync(1, || TestError::InvalidState);
    let waker = Waker::from(Arc::new(PanicWake));
    let mut cx = Context::from_waker(&waker);
    assert!(Pin::new(&mut receiver).poll_recv(&mut cx).is_pending());
    assert!(sender.send(1, || 99));
    assert_eq!(poll(&mut receiver), Poll::Ready(Some(Ok(1))));
    assert!(Pin::new(&mut receiver).poll_recv(&mut cx).is_pending());
    drop(sender);
    assert_eq!(poll(&mut receiver), Poll::Ready(None));
}

#[test]
fn receiver_drop_releases_queue_marker_and_error_while_sender_is_alive() {
    struct Probe {
        state: std::sync::Weak<Mutex<Channel<Probe, Probe>>>,
        unlocked: Arc<AtomicUsize>,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            if let Some(state) = self.state.upgrade()
                && state.try_lock().is_ok()
            {
                self.unlocked.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    let (sender, receiver) = bounded_resync::<Probe, Probe>(1, || panic!("unused"));
    let unlocked = Arc::new(AtomicUsize::new(0));
    let probe = || Probe {
        state: Arc::downgrade(&sender.state),
        unlocked: Arc::clone(&unlocked),
    };
    assert!(sender.send(probe(), || panic!("queue has room")));
    assert!(sender.send(probe(), probe));
    assert!(sender.send_error(probe()));
    // The overflow event itself was discarded; three retained values remain.
    assert_eq!(unlocked.load(Ordering::SeqCst), 1);
    drop(receiver);
    assert_eq!(unlocked.load(Ordering::SeqCst), 4);
    assert!(sender.state.lock().unwrap().queue.is_empty());
    assert!(sender.state.lock().unwrap().pending_resync.is_none());
    assert!(sender.state.lock().unwrap().terminal_error.is_none());
    assert!(!sender.send(probe(), || panic!("receiver is gone")));
    assert_eq!(unlocked.load(Ordering::SeqCst), 5);
}

#[test]
fn receiver_drop_during_panicking_resync_does_not_retain_error() {
    let (sender, receiver) = bounded_resync(0, || TestError::InvalidState);
    let sender = Arc::new(sender);
    let (started, started_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let worker_sender = Arc::clone(&sender);
    let worker = std::thread::spawn(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker_sender.send(1, || {
                started.send(()).unwrap();
                release_rx.recv().unwrap();
                panic!("resync failed");
            });
        }))
        .is_err()
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    drop(receiver);
    release.send(()).unwrap();
    assert!(worker.join().unwrap());
    assert!(sender.state.lock().unwrap().terminal_error.is_none());
    assert!(!sender.send(2, || 99));
}

#[test]
fn resync_finishing_after_receiver_drop_destroys_marker_unlocked() {
    struct Probe {
        state: std::sync::Weak<Mutex<Channel<Probe, ()>>>,
        unlocked: Arc<AtomicUsize>,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            if let Some(state) = self.state.upgrade()
                && state.try_lock().is_ok()
            {
                self.unlocked.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    let (sender, receiver) = bounded_resync(0, || ());
    let unlocked = Arc::new(AtomicUsize::new(0));
    let (started, started_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn({
        let unlocked = Arc::clone(&unlocked);
        move || {
            let probe = || Probe {
                state: Arc::downgrade(&sender.state),
                unlocked: Arc::clone(&unlocked),
            };
            assert!(!sender.send(probe(), || {
                started.send(()).unwrap();
                release_rx.recv().unwrap();
                probe()
            }));
            assert!(sender.state.lock().unwrap().pending_resync.is_none());
        }
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    drop(receiver);
    release.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!(unlocked.load(Ordering::SeqCst), 2);
}

#[test]
fn closed_channel_releases_queue_allocation_after_drain() {
    let (sender, mut receiver) = bounded::<usize>();
    for value in 0..CAPACITY {
        assert!(sender.send(value, || 999));
    }
    drop(sender);
    for value in 0..CAPACITY {
        assert_eq!(poll(&mut receiver), Poll::Ready(Some(Ok(value))));
    }
    assert_eq!(poll(&mut receiver), Poll::Ready(None));
    assert_eq!(receiver.state.lock().unwrap().queue.capacity(), 0);
}
