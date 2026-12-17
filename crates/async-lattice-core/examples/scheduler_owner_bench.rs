//! Identical scheduler workloads, with independent allocation diagnostics.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    task::{Poll, Waker},
    time::Instant,
};

use async_lattice_core::{
    executor::{BackgroundTask, TaskSpawner},
    runtime::scheduler::{Scheduler, TaskStatus},
};

struct CountingAllocator;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static REALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static DEALLOCS: AtomicUsize = AtomicUsize::new(0);
static RELEASED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: all operations delegate to System with the original arguments.
// Instrumentation uses atomics only and never performs allocations.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout.
        let result = unsafe { System.alloc(layout) };
        if COUNTING.load(Relaxed) && !result.is_null() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
        }
        result
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout.
        let result = unsafe { System.alloc_zeroed(layout) };
        if COUNTING.load(Relaxed) && !result.is_null() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
        }
        result
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: forward the allocation and layout supplied by the caller.
        let result = unsafe { System.realloc(ptr, layout, size) };
        if COUNTING.load(Relaxed) && !result.is_null() {
            REALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size, Relaxed);
            RELEASED.fetch_add(layout.size(), Relaxed);
        }
        result
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING.load(Relaxed) {
            DEALLOCS.fetch_add(1, Relaxed);
            RELEASED.fetch_add(layout.size(), Relaxed);
        }
        // SAFETY: forward the allocation and layout supplied by the caller.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const OPERATIONS: usize = 262_144;
const SAMPLES: usize = 5;

fn measure(name: &str, operations: usize, mut work: impl FnMut()) {
    // Warm up reusable state and time without incrementing counters.
    work();
    work();
    let mut samples = [0.0; SAMPLES];
    for sample in &mut samples {
        let start = Instant::now();
        work();
        *sample = start.elapsed().as_secs_f64() * 1e9 / operations as f64;
    }
    samples.sort_by(f64::total_cmp);

    // Independent allocation pass; setup and reporting are excluded.
    ALLOCS.store(0, Relaxed);
    REALLOCS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    DEALLOCS.store(0, Relaxed);
    RELEASED.store(0, Relaxed);
    COUNTING.store(true, Relaxed);
    work();
    COUNTING.store(false, Relaxed);

    let median = samples[SAMPLES / 2];
    let throughput = 1e9 / median;
    let allocated = BYTES.load(Relaxed);
    let released = RELEASED.load(Relaxed);
    let net = allocated as i128 - released as i128;
    println!(
        "{name},{operations},{median:.3},{:.3},{throughput:.0},{},{},{},{allocated},{released},{net}",
        samples[0],
        ALLOCS.load(Relaxed),
        REALLOCS.load(Relaxed),
        DEALLOCS.load(Relaxed),
    );
}

fn self_wake(width: usize) {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    let mut handles = Vec::with_capacity(width);
    for _ in 0..width {
        handles.push(spawner.spawn_task(std::future::poll_fn(|cx| {
            black_box(cx.waker()).wake_by_ref();
            Poll::Pending
        })));
    }
    let rounds = OPERATIONS / width;
    measure(&format!("self_wake_{width}"), rounds * width, || {
        for _ in 0..rounds {
            assert_eq!(scheduler.run_ready(width), width);
        }
    });
    for handle in handles {
        handle.cancel();
    }
    assert_eq!(scheduler.run_ready(width), width);
    assert_eq!(scheduler.task_count(), 0);
}

fn external_wake(width: usize) {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let saved = Arc::new(Mutex::new(None::<Waker>));
    let handle = scheduler.spawner().spawn_task({
        let saved = Arc::clone(&saved);
        std::future::poll_fn(move |cx| {
            let mut slot = saved.lock().unwrap();
            if slot.is_none() {
                *slot = Some(cx.waker().clone());
            }
            Poll::Pending
        })
    });
    scheduler.run_ready(1);
    let waker = saved.lock().unwrap().as_ref().unwrap().clone();
    let rounds = OPERATIONS / width;
    measure(&format!("external_wake_{width}"), rounds * width, || {
        for _ in 0..rounds {
            for _ in 0..width {
                black_box(&waker).wake_by_ref();
            }
            assert_eq!(scheduler.run_ready(1), 1);
        }
    });
    handle.cancel();
    scheduler.run_ready(1);
}

fn lifecycle(width: usize, cancel: bool) {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    let mut handles = Vec::with_capacity(width);
    let rounds = OPERATIONS / width;
    let case = if cancel {
        "spawn_cancel"
    } else {
        "spawn_complete"
    };
    measure(&format!("{case}_{width}"), rounds * width, || {
        for _ in 0..rounds {
            for _ in 0..width {
                handles.push(spawner.spawn_task(async {}));
            }
            if cancel {
                for handle in &handles {
                    handle.cancel();
                }
            }
            assert_eq!(scheduler.run_ready(width), width);
            let expected = if cancel {
                TaskStatus::Cancelled
            } else {
                TaskStatus::Completed
            };
            for handle in handles.drain(..) {
                assert_eq!(handle.status(), expected);
                black_box(handle);
            }
        }
    });
    assert_eq!(scheduler.task_count(), 0);
}

fn bounded_budget(width: usize, budget: usize) {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    let mut handles = Vec::with_capacity(width);
    for _ in 0..width {
        handles.push(spawner.spawn_task(std::future::poll_fn(|cx| {
            black_box(cx.waker()).wake_by_ref();
            Poll::Pending
        })));
    }
    let rounds = OPERATIONS / budget;
    measure(
        &format!("bounded_{width}_{budget}"),
        rounds * budget,
        || {
            for _ in 0..rounds {
                assert_eq!(scheduler.run_ready(black_box(budget)), budget);
            }
        },
    );
    for handle in handles {
        handle.cancel();
    }
    assert_eq!(scheduler.run_ready(width), width);
    assert_eq!(scheduler.task_count(), 0);
}

fn idle() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    measure("idle", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            assert_eq!(scheduler.run_ready(black_box(64)), 0);
        }
    });
}

fn rejected_spawns() {
    let mut scheduler = Scheduler::new(Waker::noop().clone());
    let spawner = scheduler.spawner();
    scheduler.close();
    for (name, scheduler) in [("spawn_closed", Some(scheduler)), ("spawn_orphaned", None)] {
        measure(name, OPERATIONS, || {
            for _ in 0..OPERATIONS {
                let payload = black_box([1_u8; 64]);
                let handle = spawner.spawn_task(async move {
                    black_box(payload);
                });
                assert_eq!(handle.status(), TaskStatus::Cancelled);
                black_box(handle);
            }
        });
        drop(scheduler);
    }
}

fn main() {
    println!(
        "case,operations,median_ns_per_op,min_ns_per_op,median_ops_per_sec,alloc_calls,realloc_calls,dealloc_calls,requested_bytes,released_bytes,net_bytes"
    );
    rejected_spawns();
    idle();
    for budget in [1, 2, 3, 4, 5, 8, 15, 16, 17] {
        bounded_budget(64, budget);
    }
    for width in [1, 8, 64, 512] {
        self_wake(width);
        external_wake(width);
        lifecycle(width, false);
        lifecycle(width, true);
    }
}
