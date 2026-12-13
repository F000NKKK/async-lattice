use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct Handle {
    finished: Arc<AtomicBool>,
    cancelled: Arc<AtomicUsize>,
}

impl BackgroundTask for Handle {
    fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    fn cancel(&self) {
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        self.finished.store(true, Ordering::SeqCst);
    }
}

struct Executor {
    finished: Arc<AtomicBool>,
    cancelled: Arc<AtomicUsize>,
}

impl BackgroundExecutor for Executor {
    fn spawn(&self, _: BoxTask) -> Box<dyn BackgroundTask> {
        Box::new(Handle {
            finished: self.finished.clone(),
            cancelled: self.cancelled.clone(),
        })
    }

    fn sleep(&self, _: Duration) -> BoxTask {
        Box::pin(std::future::pending())
    }
}

#[test]
fn task_set_prunes_completed_handles_and_cancels_retained_tasks() {
    let executor = Executor {
        finished: Arc::new(AtomicBool::new(false)),
        cancelled: Arc::new(AtomicUsize::new(0)),
    };
    let mut tasks = TaskSet::default();
    assert!(tasks.is_empty());
    tasks.spawn(&executor, Box::pin(std::future::pending()));
    assert_eq!(tasks.len(), 1);
    tasks.prune();
    assert_eq!(tasks.len(), 1);
    executor.finished.store(true, Ordering::SeqCst);
    tasks.prune();
    assert!(tasks.is_empty());
    assert_eq!(executor.cancelled.load(Ordering::SeqCst), 0);
    executor.finished.store(false, Ordering::SeqCst);
    tasks.spawn(&executor, Box::pin(std::future::pending()));
    drop(tasks);
    assert_eq!(executor.cancelled.load(Ordering::SeqCst), 1);
}

#[test]
fn task_guard_moves_concrete_handle_and_cancels_on_drop() {
    struct BorrowedHandle<'a> {
        finished: &'a AtomicBool,
        cancelled: &'a AtomicUsize,
    }

    impl BackgroundTask for BorrowedHandle<'_> {
        fn is_finished(&self) -> bool {
            self.finished.load(Ordering::SeqCst)
        }

        fn cancel(&self) {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
            self.finished.store(true, Ordering::SeqCst);
        }
    }

    let finished = AtomicBool::new(false);
    let cancelled = AtomicUsize::new(0);
    let guard = TaskGuard::new(BorrowedHandle {
        finished: &finished,
        cancelled: &cancelled,
    });
    assert!(!guard.is_finished());
    guard.cancel();
    assert!(guard.is_finished());
    drop(guard);
    assert_eq!(cancelled.load(Ordering::SeqCst), 2);
}

#[test]
fn task_guard_accepts_owned_dynamic_executor_handle() {
    let executor = Executor {
        finished: Arc::new(AtomicBool::new(false)),
        cancelled: Arc::new(AtomicUsize::new(0)),
    };
    let guard = TaskGuard::new(executor.spawn(Box::pin(std::future::pending())));
    assert!(!guard.is_finished());
    drop(guard);
    assert!(executor.finished.load(Ordering::SeqCst));
    assert_eq!(executor.cancelled.load(Ordering::SeqCst), 1);
}
