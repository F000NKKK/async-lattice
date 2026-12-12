use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::task::Wake;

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
    assert_eq!(completed.waiters.lock().unwrap().entries.len(), 2);
    assert_eq!(completed.complete(42), Ok(()));
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
    assert_eq!(Pin::new(&mut first).poll(&mut cx), Poll::Ready(&42));
    assert_eq!(Pin::new(&mut second).poll(&mut cx), Poll::Ready(&42));
    assert!(completed.waiters.lock().unwrap().entries.is_empty());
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
