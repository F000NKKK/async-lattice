use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::task::{Wake, Waker};

#[derive(Default)]
struct Counter(AtomicUsize);

impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn first_value_wins_and_late_waiters_are_ready() {
    let completed = Completion::new();
    assert_eq!(completed.get(), None);
    assert_eq!(completed.complete(7), Ok(()));
    assert_eq!(completed.complete(9), Err(9));
    assert_eq!(completed.get(), Some(&7));
    assert_eq!(crate::testsupport::block_on(completed.wait()), &7);
}

#[test]
fn all_live_waiters_wake_and_cancelled_waiters_unregister() {
    let completed = Completion::new();
    let counter = Arc::new(Counter::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    let mut first = completed.wait();
    let mut second = completed.wait();
    let mut cancelled = completed.wait();
    assert!(Pin::new(&mut first).poll(&mut cx).is_pending());
    assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
    assert!(Pin::new(&mut cancelled).poll(&mut cx).is_pending());
    drop(cancelled);
    assert_eq!(completed.waiters.lock().unwrap().live_count(), 2);
    assert_eq!(completed.complete(42), Ok(()));
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
    assert_eq!(Pin::new(&mut first).poll(&mut cx), Poll::Ready(&42));
    assert_eq!(Pin::new(&mut second).poll(&mut cx), Poll::Ready(&42));
    assert_eq!(completed.waiters.lock().unwrap().live_count(), 0);
}

#[test]
fn repoll_replaces_waker_without_duplicate_registration() {
    let completed = Completion::new();
    let first = Arc::new(Counter::default());
    let second = Arc::new(Counter::default());
    let old = Waker::from(first.clone());
    let new = Waker::from(second.clone());
    let mut wait = completed.wait();
    assert!(
        Pin::new(&mut wait)
            .poll(&mut Context::from_waker(&old))
            .is_pending()
    );
    assert!(
        Pin::new(&mut wait)
            .poll(&mut Context::from_waker(&new))
            .is_pending()
    );
    assert_eq!(completed.complete(()), Ok(()));
    assert_eq!(first.0.load(Ordering::SeqCst), 0);
    assert_eq!(second.0.load(Ordering::SeqCst), 1);
}

#[test]
fn panicking_waker_does_not_strand_other_waiters() {
    struct Panic;
    impl Wake for Panic {
        fn wake(self: Arc<Self>) {
            panic!("foreign wake");
        }
    }
    let completed = Completion::new();
    let bad = Waker::from(Arc::new(Panic));
    let counter = Arc::new(Counter::default());
    let good = Waker::from(counter.clone());
    let mut a = completed.wait();
    let mut b = completed.wait();
    assert!(
        Pin::new(&mut a)
            .poll(&mut Context::from_waker(&bad))
            .is_pending()
    );
    assert!(
        Pin::new(&mut b)
            .poll(&mut Context::from_waker(&good))
            .is_pending()
    );
    assert_eq!(completed.complete(()), Ok(()));
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
}

#[test]
fn completion_releases_registration_buffers_after_publication() {
    let completed = Completion::new();
    let mut waiters: Vec<_> = (0..4096).map(|_| completed.wait()).collect();
    let mut cx = Context::from_waker(Waker::noop());
    for wait in &mut waiters {
        assert!(Pin::new(wait).poll(&mut cx).is_pending());
    }
    assert_eq!(completed.waiters.lock().unwrap().live_count(), 4096);

    // Cancel half the registrations before publishing.
    waiters.truncate(2048);
    assert_eq!(completed.waiters.lock().unwrap().live_count(), 2048);
    assert_eq!(completed.complete(7), Ok(()));
    let registry = completed.waiters.lock().unwrap();
    assert_eq!(registry.live_count(), 0);
    assert_eq!(registry.registered_slots(), 0);
    let (_, active, _, spare) = registry.buffer_storage();
    assert_eq!((active, spare), (0, 0));
    drop(registry);
    for wait in &mut waiters {
        assert_eq!(Pin::new(wait).poll(&mut cx), Poll::Ready(&7));
    }
}

#[test]
fn publication_racing_registration_never_strands_a_waiter() {
    use std::{
        sync::Barrier,
        thread,
        time::{Duration, Instant},
    };

    struct ThreadWake(thread::Thread);
    impl Wake for ThreadWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    for value in 0..32 {
        let completed = Completion::new();
        let start = Barrier::new(5);
        thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
                        let mut cx = Context::from_waker(&waker);
                        let mut wait = completed.wait();
                        start.wait();
                        let deadline = Instant::now() + Duration::from_secs(5);
                        loop {
                            if let Poll::Ready(result) = Pin::new(&mut wait).poll(&mut cx) {
                                assert_eq!(*result, value);
                                break;
                            }
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            assert!(!remaining.is_zero(), "completion lost a wake");
                            thread::park_timeout(remaining);
                        }
                    })
                })
                .collect();
            start.wait();
            assert_eq!(completed.complete(value), Ok(()));
            for worker in workers {
                worker.join().unwrap();
            }
        });
        assert_eq!(completed.waiters.lock().unwrap().live_count(), 0);
    }
}

#[test]
fn repeated_poll_of_same_waiter_does_not_clone_waker() {
    static CLONES: AtomicUsize = AtomicUsize::new(0);
    let completion = Completion::new();
    let waker = crate::testsupport::clone_counting_waker(&CLONES);
    let mut cx = Context::from_waker(&waker);
    let mut wait = completion.wait();
    for _ in 0..1024 {
        assert!(Pin::new(&mut wait).poll(&mut cx).is_pending());
    }
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);
    completion.complete(7).unwrap();
    assert_eq!(Pin::new(&mut wait).poll(&mut cx), Poll::Ready(&7));
    assert_eq!(CLONES.load(Ordering::SeqCst), 1);
}

#[test]
fn cancellation_and_publication_break_retained_waker_ownership() {
    struct TaskOwner {
        _completion: Arc<Completion<()>>,
        wakes: Arc<AtomicUsize>,
    }
    impl Wake for TaskOwner {
        fn wake(self: Arc<Self>) {
            self.wakes.fetch_add(1, Ordering::SeqCst);
        }
    }

    for publish in [false, true] {
        let completion = Arc::new(Completion::new());
        let weak_completion = Arc::downgrade(&completion);
        let wakes = Arc::new(AtomicUsize::new(0));
        let owner = Arc::new(TaskOwner {
            _completion: Arc::clone(&completion),
            wakes: Arc::clone(&wakes),
        });
        let weak_owner = Arc::downgrade(&owner);
        // Transfer the owner into the waker instead of cloning it.
        let waker = Waker::from(owner);
        let mut wait = completion.wait();
        assert!(
            Pin::new(&mut wait)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        drop(waker);
        assert!(weak_owner.upgrade().is_some());

        if publish {
            completion.complete(()).unwrap();
            assert!(weak_owner.upgrade().is_none());
        }
        drop(wait);
        assert!(weak_owner.upgrade().is_none());
        assert_eq!(wakes.load(Ordering::SeqCst), usize::from(publish));
        drop(completion);
        assert!(weak_completion.upgrade().is_none());
    }
}
