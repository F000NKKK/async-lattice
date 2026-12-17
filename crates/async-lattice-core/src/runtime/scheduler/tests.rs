use super::*;
use std::sync::atomic::AtomicUsize;
use std::task::Wake;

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
fn close_publishes_all_cancellations_before_any_destructor_runs() {
    struct InspectOnDrop {
        peers: Arc<Mutex<Vec<TaskHandle>>>,
        observed: Arc<Mutex<Vec<TaskStatus>>>,
    }

    impl Drop for InspectOnDrop {
        fn drop(&mut self) {
            let peers = self.peers.lock().unwrap();
            *self.observed.lock().unwrap() = peers.iter().map(TaskHandle::status).collect();
        }
    }

    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    let peers = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let inspect = InspectOnDrop {
        peers: Arc::clone(&peers),
        observed: Arc::clone(&observed),
    };
    let first = spawner.spawn_task(async move { drop(inspect) });
    let second = spawner.spawn_task(std::future::pending());
    let third = spawner.spawn_task(std::future::pending());
    peers.lock().unwrap().extend([first, second, third]);

    scheduler.close();

    assert_eq!(*observed.lock().unwrap(), [TaskStatus::Cancelled; 3]);
    assert_eq!(scheduler.task_count(), 0);
    assert!(!scheduler.has_ready());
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

#[test]
fn concurrent_wake_storm_coalesces_to_one_poll() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(None::<Waker>));
    let polls = Arc::new(AtomicUsize::new(0));
    let task = scheduler.spawner().spawn_task({
        let saved = Arc::clone(&saved);
        let polls = Arc::clone(&polls);
        std::future::poll_fn(move |cx| {
            polls.fetch_add(1, Ordering::Relaxed);
            *saved.lock().unwrap() = Some(cx.waker().clone());
            Poll::Pending
        })
    });
    assert_eq!(scheduler.run_ready(1), 1);
    let waker = saved.lock().unwrap().take().unwrap();
    for round in 0..32 {
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..128 {
                        waker.wake_by_ref();
                    }
                });
            }
        });
        assert_eq!(scheduler.run_ready(16), 1);
        assert_eq!(polls.load(Ordering::Relaxed), round + 2);
        assert!(!scheduler.has_ready());
    }
    task.cancel();
    assert_eq!(scheduler.run_ready(16), 1);
    assert_eq!(scheduler.task_count(), 0);
    waker.wake_by_ref();
    assert!(!scheduler.has_ready());
}

#[test]
fn wake_during_poll_and_cancellation_preserve_future_ownership() {
    use std::sync::Barrier;

    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(None::<Waker>));
    let barrier = Arc::new(Barrier::new(2));
    let polls = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let probe = DropProbe(Arc::clone(&drops));
    let task = scheduler.spawner().spawn_task({
        let saved = Arc::clone(&saved);
        let barrier = Arc::clone(&barrier);
        let polls = Arc::clone(&polls);
        std::future::poll_fn(move |cx| {
            let _ = &probe;
            *saved.lock().unwrap() = Some(cx.waker().clone());
            if polls.fetch_add(1, Ordering::Relaxed) != 0 {
                barrier.wait();
                barrier.wait();
            }
            Poll::Pending
        })
    });
    assert_eq!(scheduler.run_ready(1), 1);
    let waker = saved.lock().unwrap().take().unwrap();
    waker.wake_by_ref();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            barrier.wait();
            for _ in 0..128 {
                waker.wake_by_ref();
            }
            task.cancel();
            barrier.wait();
        });
        assert_eq!(scheduler.run_ready(1), 1);
    });
    // The driver, not the producer, destroys the future.
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(task.status(), TaskStatus::Cancelled);
    assert_eq!(scheduler.task_count(), 0);
    assert_eq!(scheduler.run_ready(16), 1);
    assert!(!scheduler.has_ready());
}

#[test]
fn stale_wakes_do_not_schedule_other_tasks_after_completion() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(None::<Waker>));
    let task = scheduler.spawner().spawn_task({
        let saved = Arc::clone(&saved);
        std::future::poll_fn(move |cx| {
            *saved.lock().unwrap() = Some(cx.waker().clone());
            Poll::Ready(())
        })
    });
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(task.status(), TaskStatus::Completed);
    let old = saved.lock().unwrap().take().unwrap();
    let next = scheduler.spawner().spawn_task(async {});
    for _ in 0..128 {
        old.wake_by_ref();
    }
    assert_eq!(scheduler.run_ready(16), 1);
    assert_eq!(next.status(), TaskStatus::Completed);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn ready_queue_keeps_fifo_and_strict_budget_with_self_wake() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for index in 0..65 {
        let order = Arc::clone(&order);
        handles.push(
            scheduler
                .spawner()
                .spawn_task(std::future::poll_fn(move |cx| {
                    order.lock().unwrap().push(index);
                    cx.waker().wake_by_ref();
                    Poll::Pending
                })),
        );
    }
    assert_eq!(scheduler.run_ready(0), 0);
    for budget in [1, 2, 3, 4, 5, 15, 16, 17, 64, 65, 81] {
        assert_eq!(scheduler.run_ready(budget), budget);
    }
    let order = order.lock().unwrap();
    assert_eq!(order.len(), 273);
    for (index, &actual) in order.iter().enumerate() {
        assert_eq!(actual, index % 65);
    }
    drop(order);
    for handle in handles {
        handle.cancel();
    }
    assert_eq!(scheduler.run_ready(65), 65);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn wake_before_ready_task_poll_coalesces_without_duplicate() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(None::<Waker>));
    let polls = Arc::new(AtomicUsize::new(0));
    let second = scheduler.spawner().spawn_task({
        let saved = Arc::clone(&saved);
        let polls = Arc::clone(&polls);
        std::future::poll_fn(move |cx| {
            polls.fetch_add(1, Ordering::Relaxed);
            *saved.lock().unwrap() = Some(cx.waker().clone());
            Poll::Pending
        })
    });
    scheduler.run_ready(1);
    let waker = saved.lock().unwrap().take().unwrap();
    let first = scheduler.spawner().spawn_task({
        let waker = waker.clone();
        async move {
            for _ in 0..128 {
                waker.wake_by_ref();
            }
        }
    });
    waker.wake_by_ref();
    for _ in 0..2 {
        scheduler.spawner().spawn_task(async {});
    }
    assert_eq!(scheduler.run_ready(16), 4);
    assert_eq!(first.status(), TaskStatus::Completed);
    assert_eq!(polls.load(Ordering::Relaxed), 2);
    assert!(!scheduler.has_ready());
    second.cancel();
    assert_eq!(scheduler.run_ready(1), 1);
}

#[test]
fn ready_queue_isolates_drop_panic_and_continues_fifo() {
    struct PanicDrop;
    impl Drop for PanicDrop {
        fn drop(&mut self) {
            panic!("future destructor");
        }
    }

    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let order = Arc::new(Mutex::new(Vec::new()));
    let pending = scheduler.spawner().spawn_task({
        let order = Arc::clone(&order);
        std::future::poll_fn(move |cx| {
            order.lock().unwrap().push(0);
            cx.waker().wake_by_ref();
            Poll::Pending
        })
    });
    let bomb = PanicDrop;
    let cancelled = scheduler.spawner().spawn_task(async move {
        let _bomb = bomb;
        std::future::pending::<()>().await;
    });
    cancelled.cancel();
    for index in 1..=4 {
        let order = Arc::clone(&order);
        scheduler.spawner().spawn_task(async move {
            order.lock().unwrap().push(index);
        });
    }
    assert_eq!(scheduler.run_ready(6), 6);
    assert_eq!(scheduler.task_count(), 1);
    assert_eq!(cancelled.status(), TaskStatus::Cancelled);
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 4, 0]);
    pending.cancel();
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn single_budget_keeps_fifo_with_many_ready_tasks() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for index in 0..33 {
        let order = Arc::clone(&order);
        handles.push(scheduler.spawner().spawn_task(async move {
            order.lock().unwrap().push(index);
        }));
    }
    for _ in 0..33 {
        assert_eq!(scheduler.run_ready(1), 1);
    }
    assert_eq!(*order.lock().unwrap(), (0..33).collect::<Vec<_>>());
    assert_eq!(scheduler.run_ready(1), 0);
    assert_eq!(scheduler.task_count(), 0);
    assert!(
        handles
            .iter()
            .all(|handle| handle.status() == TaskStatus::Completed)
    );
}

#[test]
fn variable_budgets_preserve_concurrent_wakes() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(Vec::<Waker>::new()));
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for index in 0..33 {
        let saved = Arc::clone(&saved);
        let order = Arc::clone(&order);
        let mut initialized = false;
        handles.push(
            scheduler
                .spawner()
                .spawn_task(std::future::poll_fn(move |cx| {
                    if !initialized {
                        saved.lock().unwrap().push(cx.waker().clone());
                        initialized = true;
                    }
                    order.lock().unwrap().push(index);
                    Poll::Pending
                })),
        );
    }
    assert_eq!(scheduler.run_ready(33), 33);
    let wakers = saved.lock().unwrap().clone();
    order.lock().unwrap().clear();
    for round in 0..8 {
        wakers[0].wake_by_ref();
        assert_eq!(scheduler.run_ready(16), 1);
        assert!(!scheduler.has_ready());
        for waker in &wakers[1..] {
            waker.wake_by_ref();
        }
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for waker in &wakers[1..] {
                    waker.wake_by_ref();
                }
            });
        });
        assert_eq!(scheduler.run_ready(1), 1);
        assert_eq!(scheduler.run_ready(31), 31);
        assert!(!scheduler.has_ready());
        let actual = order.lock().unwrap();
        assert_eq!(actual.len(), (round + 1) * 33);
        assert_eq!(&actual[round * 33..], &(0..33).collect::<Vec<_>>());
    }
    for handle in handles {
        handle.cancel();
    }
    assert_eq!(scheduler.run_ready(33), 33);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn waiter_index_and_scheduler_share_cancel_reuse_and_notification_epochs() {
    use crate::runtime::waiters::{WaiterKey, WaiterRegistry, wake_drained};

    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let registry = Arc::new(Mutex::new(WaiterRegistry::new()));
    let keys = Arc::new(Mutex::new(vec![None::<WaiterKey>; 131]));
    let polls = Arc::new((0..131).map(|_| AtomicUsize::new(0)).collect::<Vec<_>>());

    let spawner = scheduler.spawner();
    let spawn = |index: usize| {
        let registry = Arc::clone(&registry);
        let keys = Arc::clone(&keys);
        let polls = Arc::clone(&polls);
        spawner.spawn_task(std::future::poll_fn(move |cx| {
            if polls[index].fetch_add(1, Ordering::Relaxed) == 0 {
                let waker = cx.waker().clone();
                let displaced = {
                    let mut keys = keys.lock().unwrap();
                    registry.lock().unwrap().register(&mut keys[index], waker)
                };
                drop(displaced);
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        }))
    };
    let mut handles: Vec<_> = (0..131).map(&spawn).collect();
    assert_eq!(scheduler.run_ready(131), 131);
    assert_eq!(registry.lock().unwrap().live_count(), 131);
    for index in [0, 64, 130] {
        let removed = {
            let mut keys = keys.lock().unwrap();
            registry.lock().unwrap().remove(&mut keys[index])
        };
        drop(removed);
        handles[index].cancel();
    }
    assert_eq!(scheduler.run_ready(3), 3);
    assert_eq!(registry.lock().unwrap().live_count(), 128);
    // Refill holes across multiple words before draining the registry.
    for index in [0, 64, 130] {
        polls[index].store(0, Ordering::Relaxed);
        handles[index] = spawn(index);
    }
    assert_eq!(scheduler.run_ready(3), 3);
    assert_eq!(registry.lock().unwrap().registered_slots(), 131);
    assert_eq!(registry.lock().unwrap().live_count(), 131);
    let mut drained = registry.lock().unwrap().start_drain().unwrap();
    wake_drained(&mut drained);
    assert!(!registry.lock().unwrap().finish_drain(&mut drained));
    for budget in [1, 3, 4, 16, 17, 90] {
        assert_eq!(scheduler.run_ready(budget), budget);
    }
    assert_eq!(scheduler.task_count(), 0);
    assert!(!scheduler.has_ready());
    for (index, handle) in handles.iter().enumerate() {
        assert_eq!(handle.status(), TaskStatus::Completed);
        assert_eq!(polls[index].load(Ordering::Relaxed), 2);
    }
    assert_eq!(registry.lock().unwrap().live_count(), 0);
}

#[test]
fn moving_poll_owner_does_not_retain_an_extra_signal_reference() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(None::<Waker>));
    let polls = Arc::new(AtomicUsize::new(0));
    let task = scheduler.spawner().spawn_task({
        let saved = Arc::clone(&saved);
        let polls = Arc::clone(&polls);
        std::future::poll_fn(move |cx| {
            if polls.fetch_add(1, Ordering::Relaxed) == 0 {
                *saved.lock().unwrap() = Some(cx.waker().clone());
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
    });
    assert_eq!(Arc::strong_count(&task.0), 2);
    for _ in 0..256 {
        assert_eq!(scheduler.run_ready(1), 1);
        assert_eq!(Arc::strong_count(&task.0), 3);
    }
    assert_eq!(polls.load(Ordering::Relaxed), 256);
    task.cancel();
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(Arc::strong_count(&task.0), 2);
    let stale = saved.lock().unwrap().take().unwrap();
    stale.wake_by_ref();
    assert!(!scheduler.has_ready());
    drop(stale);
    assert_eq!(Arc::strong_count(&task.0), 1);
}

#[test]
fn reused_slot_rejects_delayed_publication_and_stale_fifo_entry() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let first = scheduler.spawner().spawn_task(std::future::poll_fn(|cx| {
        cx.waker().wake_by_ref();
        Poll::Ready(())
    }));
    let old = first.0.id;
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(first.status(), TaskStatus::Completed);
    assert_eq!(scheduler.task_count(), 0);

    let second = scheduler.spawner().spawn_task(std::future::pending());
    assert_ne!(old, second.0.id);
    assert_eq!(old.index(), second.0.id.index());
    // A previous generation's queued entry consumes budget, but cannot poll
    // the new task. A delayed producer also cannot enqueue the old ID.
    scheduler.0.enqueue(old);
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(scheduler.task_count(), 1);
    assert!(scheduler.has_ready());
    assert_eq!(scheduler.run_ready(1), 1);
    assert!(!scheduler.has_ready());
    scheduler.0.enqueue(old);
    assert!(!scheduler.has_ready());
    second.cancel();
    assert_eq!(scheduler.run_ready(1), 1);
    assert_eq!(scheduler.task_count(), 0);
}

#[test]
fn task_slots_reuse_storage_under_churn() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let first = scheduler.spawner().spawn_task(async {});
    let index = first.0.id.index();
    let capacity = scheduler.0.lock().tasks.slot_count();
    assert_eq!(scheduler.run_ready(1), 1);

    for _ in 0..256 {
        let handle = scheduler.spawner().spawn_task(async {});
        assert_eq!(handle.0.id.index(), index);
        assert_eq!(scheduler.run_ready(1), 1);
        assert_eq!(handle.status(), TaskStatus::Completed);
        assert_eq!(scheduler.task_count(), 0);
    }
    assert_eq!(scheduler.0.lock().tasks.slot_count(), capacity);
}
