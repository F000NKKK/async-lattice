//! Measures scheduler queue notifications without native I/O or timer work.
//! Run: cargo run --release -p async-lattice-core --example scheduler_notify_bench

use async_lattice_core::{
    executor::{BackgroundTask, TaskSpawner},
    runtime::scheduler::Scheduler,
};
use std::{
    future,
    hint::black_box,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Wake, Waker},
    time::Instant,
};

#[derive(Default)]
struct Driver(AtomicUsize);

impl Wake for Driver {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn batch(n: usize, cancel: bool) -> f64 {
    let driver = Arc::new(Driver::default());
    let mut scheduler = Scheduler::new(Waker::from(Arc::clone(&driver)));
    let spawner = scheduler.spawner();
    let start = Instant::now();
    for _ in 0..n {
        if cancel {
            let task = spawner.spawn_task(future::pending());
            black_box(scheduler.run_ready(1));
            task.cancel();
            black_box(scheduler.run_ready(1));
        } else {
            black_box(spawner.spawn_task(async {}));
            black_box(scheduler.run_ready(1));
        }
    }
    let elapsed = start.elapsed().as_nanos() as f64 / n as f64;
    assert_eq!(scheduler.task_count(), 0);
    assert_eq!(
        driver.0.load(Ordering::Relaxed),
        if cancel { 2 * n } else { n }
    );
    elapsed
}

fn main() {
    black_box(batch(100_000, false));
    black_box(batch(100_000, true));
    let completed = batch(1_000_000, false);
    let cancelled = batch(1_000_000, true);
    println!("case,ns_per_operation");
    println!("spawn_and_drain,{completed:.5}");
    println!("spawn_poll_cancel_and_drain,{cancelled:.5}");
}
