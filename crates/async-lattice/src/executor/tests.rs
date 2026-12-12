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
