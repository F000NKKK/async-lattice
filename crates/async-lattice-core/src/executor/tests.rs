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
    tasks.spawn(&executor as &dyn BackgroundExecutor, std::future::pending());
    assert_eq!(tasks.len(), 1);
    tasks.prune();
    assert_eq!(tasks.len(), 1);
    executor.finished.store(true, Ordering::SeqCst);
    tasks.prune();
    assert!(tasks.is_empty());
    assert_eq!(executor.cancelled.load(Ordering::SeqCst), 0);
    executor.finished.store(false, Ordering::SeqCst);
    tasks.spawn(&executor as &dyn BackgroundExecutor, std::future::pending());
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

#[test]
fn guarded_spawn_supports_static_and_dynamic_dispatch() {
    struct Concrete<'a>(&'a AtomicUsize);

    impl BackgroundTask for Concrete<'_> {
        fn is_finished(&self) -> bool {
            self.0.load(Ordering::SeqCst) != 0
        }

        fn cancel(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Scheduler<'a>(&'a AtomicUsize);

    impl<'a> TaskSpawner for Scheduler<'a> {
        type Handle = Concrete<'a>;

        fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) -> Self::Handle {
            drop(task);
            Concrete(self.0)
        }
    }

    let cancelled = AtomicUsize::new(0);
    let scheduler = Scheduler(&cancelled);
    let mut tasks = TaskSet::default();
    tasks.spawn(&scheduler, std::future::pending());
    assert_eq!(tasks.len(), 1);
    drop(tasks);
    assert_eq!(cancelled.swap(0, Ordering::SeqCst), 1);
    let guard = scheduler.spawn_guarded(std::future::pending());
    assert!(!guard.is_finished());
    drop(guard);
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);

    let executor = Executor {
        finished: Arc::new(AtomicBool::new(false)),
        cancelled: Arc::new(AtomicUsize::new(0)),
    };
    let dynamic: &dyn BackgroundExecutor = &executor;
    let guard = dynamic.spawn_guarded(std::future::pending());
    drop(guard);
    assert_eq!(executor.cancelled.load(Ordering::SeqCst), 1);
}

#[test]
fn task_set_retains_concrete_handles_without_erasure() {
    let finished = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicUsize::new(0));
    let mut tasks = TaskSet::<Handle>::default();
    tasks.insert(Handle {
        finished: finished.clone(),
        cancelled: cancelled.clone(),
    });
    assert_eq!(tasks.len(), 1);
    tasks.prune();
    assert_eq!(tasks.len(), 1);
    drop(tasks);
    assert!(finished.load(Ordering::SeqCst));
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
}
