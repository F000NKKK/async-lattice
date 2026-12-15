use super::*;
use std::sync::atomic::AtomicUsize;

struct DropProbe(Arc<AtomicUsize>);

struct PanickingDrop {
    drops: Arc<AtomicUsize>,
    outcome: Poll<()>,
}

impl Future for PanickingDrop {
    type Output = ();

    fn poll(self: std::pin::Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        self.outcome
    }
}

impl Drop for PanickingDrop {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
        panic!("task destructor");
    }
}

impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn scheduling_is_lazy_and_cancellation_drops_only_on_driver() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let count = Arc::new(AtomicUsize::new(0));
    let probe = DropProbe(Arc::clone(&count));
    let handle = scheduler.spawner().spawn_task(async move {
        let _probe = probe;
        std::future::pending::<()>().await;
    });
    assert_eq!(scheduler.task_count(), 1);
    scheduler.run_ready(1);
    assert!(!scheduler.has_ready());
    handle.cancel();
    handle.cancel();
    assert_eq!(handle.status(), TaskStatus::Cancelled);
    assert_eq!(count.load(Ordering::Relaxed), 0);
    scheduler.run_ready(1);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn self_wake_is_coalesced_and_fifo_budget_is_bounded() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let count = Arc::new(AtomicUsize::new(0));
    let ticks = Arc::clone(&count);
    let spinner = scheduler
        .spawner()
        .spawn_task(std::future::poll_fn(move |cx| {
            ticks.fetch_add(1, Ordering::Relaxed);
            cx.waker().wake_by_ref();
            cx.waker().wake_by_ref();
            Poll::Pending
        }));
    let done = scheduler.spawner().spawn_task(async {});
    assert_eq!(scheduler.run_ready(2), 2);
    assert_eq!(done.status(), TaskStatus::Completed);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert_eq!(scheduler.run_ready(3), 3);
    assert_eq!(count.load(Ordering::Relaxed), 4);
    spinner.cancel();
    scheduler.run_ready(1);
    assert!(!scheduler.has_ready());
}

#[test]
fn scheduler_notifies_the_driver_by_reference_on_an_empty_to_ready_transition() {
    #[derive(Default)]
    struct Driver {
        owned: AtomicUsize,
        borrowed: AtomicUsize,
        owners_at_wake: AtomicUsize,
    }

    impl Wake for Driver {
        fn wake(self: Arc<Self>) {
            self.owned.fetch_add(1, Ordering::Relaxed);
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.borrowed.fetch_add(1, Ordering::Relaxed);
            self.owners_at_wake
                .store(Arc::strong_count(self), Ordering::Relaxed);
        }
    }

    let driver = Arc::new(Driver::default());
    let mut scheduler = Scheduler::new(Waker::from(Arc::clone(&driver)));
    let spawner = scheduler.spawner();
    let first = spawner.spawn_task(std::future::pending());
    let next = spawner.spawn_task(std::future::pending());
    assert_eq!(driver.borrowed.load(Ordering::Relaxed), 1);
    assert_eq!(scheduler.run_ready(2), 2);
    assert!(!scheduler.has_ready());

    first.cancel();
    next.cancel();
    assert_eq!(driver.borrowed.load(Ordering::Relaxed), 2);
    assert_eq!(driver.owned.load(Ordering::Relaxed), 0);
    assert_eq!(driver.owners_at_wake.load(Ordering::Relaxed), 2);
    assert_eq!(scheduler.run_ready(2), 2);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn shutdown_cancels_pending_and_rejects_new_tasks() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    let task = spawner.spawn_task(std::future::pending());
    scheduler.close();
    assert_eq!(task.status(), TaskStatus::Cancelled);
    assert_eq!(spawner.spawn_task(async {}).status(), TaskStatus::Cancelled);
    drop(scheduler);
    assert_eq!(spawner.spawn_task(async {}).status(), TaskStatus::Cancelled);
}

#[test]
fn a_panicking_task_does_not_stop_the_next_task() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let failed = scheduler
        .spawner()
        .spawn_task(async { panic!("task panic") });
    let next = scheduler.spawner().spawn_task(async {});
    scheduler.run_ready(2);
    assert_eq!(failed.status(), TaskStatus::Panicked);
    assert_eq!(next.status(), TaskStatus::Completed);
}

#[test]
fn future_destructor_panic_does_not_interrupt_ready_queue() {
    for (outcome, status) in [
        (Poll::Ready(()), TaskStatus::Completed),
        (Poll::Pending, TaskStatus::Cancelled),
    ] {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut scheduler = Scheduler::new(Waker::noop().clone());
        let first = scheduler.spawner().spawn_task(PanickingDrop {
            drops: Arc::clone(&drops),
            outcome,
        });
        if outcome.is_pending() {
            assert_eq!(scheduler.run_ready(1), 1);
            first.cancel();
        }
        let next = scheduler.spawner().spawn_task(async {});
        assert_eq!(scheduler.run_ready(2), 2);
        assert_eq!(first.status(), status);
        assert_eq!(next.status(), TaskStatus::Completed);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert_eq!(scheduler.task_count(), 0);
    }
}

#[test]
fn closing_releases_remaining_tasks_and_returns_cancelled_on_rejection() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    let make_task = |drops: &Arc<AtomicUsize>| PanickingDrop {
        drops: Arc::clone(drops),
        outcome: Poll::Pending,
    };
    let drops = Arc::new(AtomicUsize::new(0));
    let first = spawner.spawn_task(make_task(&drops));
    let other_drops = Arc::new(AtomicUsize::new(0));
    let probe = DropProbe(Arc::clone(&other_drops));
    let other = spawner.spawn_task(async move { drop(probe) });
    scheduler.close();
    assert_eq!(first.status(), TaskStatus::Cancelled);
    assert_eq!(other.status(), TaskStatus::Cancelled);
    assert_eq!(other_drops.load(Ordering::Relaxed), 1);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(
        spawner.spawn_task(make_task(&drops)).status(),
        TaskStatus::Cancelled
    );
    drop(scheduler);
    assert_eq!(
        spawner.spawn_task(make_task(&drops)).status(),
        TaskStatus::Cancelled
    );
    assert_eq!(drops.load(Ordering::Relaxed), 3);
}

#[test]
fn panicking_payload_destructor_does_not_leave_an_owned_task_behind() {
    struct PanickingPayload(Arc<AtomicUsize>);

    impl Drop for PanickingPayload {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("panic while disposing of the task's payload");
        }
    }

    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let payload_drops = Arc::new(AtomicUsize::new(0));
    let payload = PanickingPayload(Arc::clone(&payload_drops));
    let failed = scheduler.spawner().spawn_task(async move {
        std::panic::panic_any(payload);
    });
    let next = scheduler.spawner().spawn_task(async {});

    assert_eq!(scheduler.run_ready(2), 2);
    assert_eq!(payload_drops.load(Ordering::Relaxed), 1);
    assert_eq!(failed.status(), TaskStatus::Panicked);
    assert_eq!(next.status(), TaskStatus::Completed);
    assert_eq!(scheduler.task_count(), 0);
    assert!(!scheduler.has_ready());
}
